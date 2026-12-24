//! Stateful bridge between an IBKR Flex statement and the IBKR page of the Broker tab
//! (`ui::brokers`) and its settings card (Settings ▸ Brokers, `ui::settings::ibkr_flex`).
//!
//! The host owns the query id the user typed (a setting, entered in Settings ▸ Brokers), the token
//! (the operating system's secret store, through `keychain::flex_token`), the statement last read (a
//! setting, so the tab and the cost-basis lines on charts show what the account held after a restart
//! without asking IBKR again), and the option chains the page's cards read their greeks and playbook
//! from while it draws (`options`).
//!
//! A statement is read twice from one delivery: into the typed positions and fills the page draws
//! today, and into the report that keeps every section and column the query carried. The two are
//! written beside each other under their own settings, so a restart shows what the account held and
//! what the query carried without asking IBKR again.
//!
//! A statement is built by IBKR when asked, so a fetch is a job that can run for half a minute: the
//! host starts it on the statements' worker, says `reading`, and publishes what came back on `tick`.
//! Nothing here trades: IBKR is read, never written to.

use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::portfolio::PortfolioCurrency;
use crate::model::statement::columns::{DataColumns, SectionColumns};
use crate::model::statement::positions;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::ibkr_flex::{self as ibkr, FlexError};
use crate::service::keychain::flex_token::FlexTokenStore;
use crate::service::notify::Notify;
use crate::service::portfolio::quotes::PortfolioFxRates;
use crate::service::webhook::delivery::SecretStoreError;
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use degenview_broker_core::{Nav, ParsedPositions, Report, market_key};
use degenview_market::error::ProviderError;
use degenview_market::venue::search::StockListing;
use degenview_market_core::DataSource;
use degenview_market_core::market::option;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

mod options;

/// The setting holding the user's Flex query id.
const QUERY_ID: &str = "ibkr.flexQueryId";
/// The setting holding the statement last read, with when it was read.
const STATEMENT: &str = "ibkr.statement";
/// The setting holding the statement as its delivery wrote it: every section and column, including
/// the ones the typed statement does not carry. Written beside [`STATEMENT`], never instead of it.
const REPORT: &str = "ibkr.report";
/// The setting holding the columns the user chose for each section's raw table.
const DATA_COLUMNS: &str = "ibkr.dataColumns";
/// The setting holding the rules that put marks on a market's chart: the built-ins and the levels a
/// person added. Local-only, like the statement.
const RULES: &str = "ibkr.rules";
/// The setting holding whether the account's positions are kept in a watchlist, and where their
/// tickers are looked up. Local-only, like the statement.
const WATCHLIST: &str = "ibkr.watchlist";
/// How long a lookup that failed waits before the statement's tickers are checked again.
const LOOKUP_RETRY_MS: i64 = 60 * 1_000;

/// The statement last read, as it is written down: the positions, the moment they were read so
/// the tab can say how old they are, and what the account was worth in dollars when the app's rate
/// service could say so — worked out once, on the worker that read the statement.
///
/// `version` is the typed reader's: bump [`STATEMENT_VERSION`] whenever the reader starts keeping
/// something an older build dropped. A statement written before this field existed reads as
/// version 0 and is re-read from [`REPORT`] at the next start, so a reader fix reaches statements
/// cached before it without asking IBKR again.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct CachedStatement {
    #[serde(default)]
    version: u32,
    read_at: i64,
    positions: ParsedPositions,
    /// Absent from a statement written down before the account's value was converted.
    #[serde(default)]
    nav_usd: Option<NavInUsd>,
}

/// The typed reader's version, written with every statement. 1 is the first versioned statement:
/// long options named by plain ticker and separate fields, and each row's `fxRateToBase`, are kept.
const STATEMENT_VERSION: u32 = 1;

/// How often an automatic refresh may ask IBKR: five minutes from the last attempt, whether it
/// answered or failed.
const AUTO_REFRESH_INTERVAL_MS: i64 = 5 * 60 * 1_000;

/// The report last read, as it is written down: every section and column the delivery carried.
/// Kept apart from [`CachedStatement`] so a store written before the report existed still reads,
/// and a report that cannot be read costs only the data panel.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct CachedReport {
    report: Report,
}

/// The statement's own figure in dollars, as the app's rate service converts it: an estimate drawn
/// beside the statement's figure, never instead of it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct NavInUsd {
    /// What the account was worth.
    pub total: f64,
    /// Units of dollars per unit of the statement's currency.
    pub rate: f64,
    /// The day the rate was observed on: the caption's date, which is the rate's and not the
    /// statement's when the market was shut on the report date.
    pub rate_ms: i64,
}

/// What one fetch brought back: both readings of the statement, and the dollars its figure
/// converts to.
type Fetched = (Result<ibkr::FetchedStatement, FlexError>, Option<NavInUsd>);

/// Whether the account's positions are kept in a watchlist, and the provider their tickers are
/// looked up on. Saved under [`WATCHLIST`].
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct WatchlistPrefs {
    pub enabled: bool,
    pub source: DataSource,
}

impl Default for WatchlistPrefs {
    /// Off, and looked up on Interactive Brokers first; when the TWS/IB Gateway connection is not
    /// there, the list falls back to Yahoo Finance as it does for Alpaca without a key.
    fn default() -> Self {
        Self {
            enabled: false,
            source: DataSource::Ibkr,
        }
    }
}

/// What the tab draws, in one value a frame takes without holding the host's work.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IbkrSnapshot {
    /// The query id, as typed.
    pub query_id: String,
    /// Whether a token is saved. Known without reading it, so a frame raises no Keychain prompt.
    pub token_saved: bool,
    /// The typed statement last read: what the tab lists and charts draw their cost-basis line
    /// from.
    pub positions: Option<Arc<ParsedPositions>>,
    /// The implied volatility of each held option contract, by [`market_key`] of its OCC symbol:
    /// the contract's chain answer while the IBKR page draws. Empty while a chain is on its way.
    pub implied_vols: Arc<HashMap<String, f64>>,
    /// The last trade of each held option contract, by the same key: what the page's playbook
    /// reads a captured premium from. Empty for a contract the chain carries no trade for.
    pub option_prices: Arc<HashMap<String, f64>>,
    /// Each option chain's underlying price, by [`market_key`] of the underlying: the fallback
    /// between a live quote and the statement's mark.
    pub chain_underlyings: Arc<HashMap<String, f64>>,
    /// The statement as its delivery wrote it: every section and column the query carried, which
    /// is what the page's data panel reads. Written beside the typed statement under `ibkr.report`.
    pub report: Option<Arc<Report>>,
    /// The columns the user chose for each section's raw table: which to show, their order and
    /// their names. Local-only, and kept when the statement is forgotten.
    pub data_columns: Arc<DataColumns>,
    /// The rules that turn the statement into chart marks: the built-ins and the levels a person
    /// added. Local-only.
    pub rules: Arc<crate::model::RuleSet>,
    /// Bumped whenever the statement or the raw-table columns change. A page keeps the measured
    /// widths of a statement and measures them again only when this number moves.
    pub revision: u64,
    /// What the account was worth in dollars, when the app's rate service could convert the
    /// statement's own figure: drawn beside it as an estimate.
    pub nav_usd: Option<NavInUsd>,
    /// When that statement was read (ms since the epoch), for the tab's line about its age.
    pub read_at: Option<i64>,
    /// Whether a statement is being fetched right now.
    pub reading: bool,
    /// When the last fetch attempt started (ms since the epoch), so an automatic refresh waits
    /// five minutes from it; an attempt that failed waits as long.
    pub last_attempt_ms: Option<i64>,
    /// What went wrong last reading the statement, in the language in use: a refusal, a wait that
    /// ran out.
    pub problem: Option<String>,
    /// What went wrong saving or removing the token, in the language in use. The Settings card
    /// shows it; a statement's failure is `problem`.
    pub token_problem: Option<String>,
    /// Whether the account's positions are kept in a watchlist, and where their tickers are looked
    /// up. Settings ▸ Brokers shows and changes it.
    pub watchlist: WatchlistPrefs,
    /// Whether the chosen provider was unavailable (Alpaca without a saved key, or Interactive
    /// Brokers not reachable), so the list is kept on Yahoo Finance, which needs none. The
    /// Settings card says so.
    pub watchlist_fallback: bool,
    /// What went wrong keeping that watchlist, in the language in use.
    pub watchlist_problem: Option<String>,
}

impl IbkrSnapshot {
    /// Whether a statement can be asked for: a query id is set and a token is saved.
    pub fn is_connected(&self) -> bool {
        !self.query_id.trim().is_empty() && self.token_saved
    }

    /// Whether the first read should start now: both halves of the setup are there and no
    /// statement has been read yet. That is what entering the second of them asks for; a statement
    /// already on screen waits for the Refresh button.
    pub fn wants_initial_refresh(&self) -> bool {
        self.is_connected() && self.positions.is_none() && !self.reading
    }

    /// Whether an automatic refresh is due: a statement can be asked for, none is being read, and
    /// five minutes have passed since the last attempt. A failed attempt waits as long as one that
    /// answered.
    pub fn auto_refresh_due(&self, now_ms: i64) -> bool {
        if !self.is_connected() || self.reading {
            return false;
        }
        self.last_attempt_ms
            .is_none_or(|at| now_ms.saturating_sub(at) >= AUTO_REFRESH_INTERVAL_MS)
    }
}

pub struct IbkrHost {
    store: SharedStore,
    tokens: &'static FlexTokenStore,
    /// The app's own rates, for the dollars the statement's figure converts to.
    fx: Arc<dyn PortfolioFxRates>,
    snapshot: IbkrSnapshot,
    pending: Option<Pending<Fetched>>,
    /// How the statement's tickers become watchlist rows, between frames.
    lookups: Lookups,
    /// The statement revision at which the chosen provider was unavailable: a statement read after
    /// it gives the choice another try, so a key or connection saved in between moves the list back.
    watchlist_fallback_revision: Option<u64>,
    /// The chains the IBKR page's option cards read their greeks and the playbook from.
    chains: options::Chains,
    /// The statement revision and chain version the published volatilities and prices were built
    /// from, so a frame with nothing new does not build them again.
    options_at: Option<(u64, u64)>,
    /// A test's host that never asks for chains, so the volatilities it planted stay.
    #[cfg(test)]
    chains_disabled: bool,
    /// The provider lookup, a test's own or the app's.
    lookup: fn(DataSource, &str) -> Lookup,
}

/// What a provider says of a ticker: the company and exchange it lists it as, or that it lists no
/// such market.
type Lookup = Result<Option<StockListing>, ProviderError>;

/// The tickers of the statement the positions watchlist follows, checked against the chosen
/// provider and kept between frames. A ticker is asked for once per provider: the answer, even "no
/// such market", is kept, and only a failed lookup is tried again.
#[derive(Default)]
struct Lookups {
    /// The provider the answers below were asked of. A change forgets them all.
    source: Option<DataSource>,
    /// Each ticker's answer, by the ticker as the provider writes it.
    answers: HashMap<String, Option<StockListing>>,
    /// The lookups running for the tickers not answered yet.
    pending: Option<Pending<Vec<(String, Lookup)>>>,
    /// When a failed lookup may be tried again (ms since the epoch): the list keeps what it has
    /// until then rather than dropping rows the provider did not refuse.
    retry_at_ms: Option<i64>,
    /// The statement revision and choices last written to the list: an unchanged statement, a
    /// frame later, writes nothing.
    applied: Option<(u64, WatchlistPrefs)>,
}

impl Lookups {
    fn of(source: DataSource) -> Self {
        Self {
            source: Some(source),
            ..Self::default()
        }
    }
}

impl IbkrHost {
    /// The host for `store`, whose token lives in `tokens`: the app's secret store, or a memory one
    /// in a test. `fx` is the app's rate service, which converts the statement's figure to dollars on
    /// the worker that reads it.
    pub fn new(
        store: SharedStore,
        tokens: &'static FlexTokenStore,
        fx: Arc<dyn PortfolioFxRates>,
    ) -> Self {
        let query_id = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<String>(QUERY_ID))
            .unwrap_or_default();
        let cached = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<CachedStatement>(STATEMENT));
        let cached_report = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<CachedReport>(REPORT));
        let data_columns = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<DataColumns>(DATA_COLUMNS))
            .unwrap_or_default();
        let rules = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<crate::model::RuleSet>(RULES))
            .unwrap_or_default()
            .normalized();
        let token_saved = tokens.is_configured();
        let mut snapshot = IbkrSnapshot {
            query_id,
            token_saved,
            data_columns: Arc::new(data_columns),
            rules: Arc::new(rules),
            revision: 1,
            ..IbkrSnapshot::default()
        };
        // A statement is only shown while the token that read it is still saved: removing the token
        // disconnects the account, and a setting that could not be removed must not bring the data
        // back at the next start.
        if let Some(mut cached) = cached.filter(|_| token_saved) {
            // The dollars are an estimate at the rate of the statement's own day, or of the last
            // business day before it. A rate from further back — the cache used to search a week —
            // is not that estimate, so it is dropped here; a refresh works out the right one.
            if let Some(usd) = cached.nav_usd.as_ref()
                && let Some(report_date) = cached
                    .positions
                    .nav
                    .as_ref()
                    .and_then(|nav| nav.report_date)
                && usd.rate_ms < crate::service::fx::previous_business_day(report_date)
            {
                cached.nav_usd = None;
            }
            // A statement written by an older reader kept only its typed projection, not the rows
            // that reader dropped. The report is the delivery itself, so re-reading it brings those
            // rows back without a fetch. No report leaves the typed statement as it is: a start
            // never asks IBKR by itself.
            if cached.version < STATEMENT_VERSION
                && let Some(cached_report) = cached_report.as_ref()
                && !cached_report.report.sections.is_empty()
            {
                cached.positions =
                    degenview_broker_core::ibkr::flex::positions_from_report(&cached_report.report);
                cached.version = STATEMENT_VERSION;
                // Written now, so the next start reads a current statement. The read time and the
                // dollars converted from the account's figure are the ones it was read with.
                if let Ok(store) = store.lock() {
                    let _ = store.set_setting(STATEMENT, &cached);
                }
            }
            snapshot.positions = Some(Arc::new(cached.positions));
            snapshot.read_at = Some(cached.read_at);
            snapshot.nav_usd = cached.nav_usd;
        }
        // The report is its own setting, so a store written before it existed still reads: the
        // typed statement is shown, and the data panel waits for the next refresh.
        if let Some(cached) = cached_report.filter(|_| token_saved) {
            snapshot.report = Some(Arc::new(cached.report));
        }
        snapshot.watchlist = store
            .lock()
            .ok()
            .and_then(|store| store.setting::<WatchlistPrefs>(WATCHLIST))
            .unwrap_or_default();
        Self {
            store,
            tokens,
            fx,
            snapshot,
            pending: None,
            lookups: Lookups::default(),
            watchlist_fallback_revision: None,
            chains: options::Chains::default(),
            options_at: None,
            #[cfg(test)]
            chains_disabled: false,
            lookup: crate::service::stock_listing,
        }
    }

    /// The lookup a test answers with, without a provider or a network.
    #[cfg(test)]
    fn with_lookup(mut self, lookup: fn(DataSource, &str) -> Lookup) -> Self {
        self.lookup = lookup;
        self
    }

    /// The chain fetcher a test answers with, without a provider or a network.
    #[cfg(test)]
    fn with_chain_lookup(mut self, lookup: options::ChainLookup) -> Self {
        self.chains.set_lookup(lookup);
        self
    }

    /// A host whose chain fetches fail at once, for a test that never wants the network.
    #[cfg(test)]
    pub(crate) fn without_chains(mut self) -> Self {
        self.chains_disabled = true;
        self.chains
            .set_lookup(|_, _| Err(ProviderError::interrupted(DataSource::Yahoo)));
        self
    }

    /// Plants the implied volatilities a chain fetch would have published, so a page or card test
    /// needs no network.
    #[cfg(test)]
    pub fn plant_implied_vols(&mut self, vols: impl IntoIterator<Item = (String, f64)>) {
        self.snapshot.implied_vols = Arc::new(vols.into_iter().collect());
        self.options_at = Some((self.snapshot.revision, self.chains.version()));
    }

    /// Plants the chain's last prices, so a page test draws the playbook without a network.
    #[cfg(test)]
    pub fn plant_option_prices(&mut self, prices: impl IntoIterator<Item = (String, f64)>) {
        self.snapshot.option_prices = Arc::new(prices.into_iter().collect());
        self.options_at = Some((self.snapshot.revision, self.chains.version()));
    }

    /// Plants the chain's underlying prices, so a page test prices the cards without a network.
    #[cfg(test)]
    pub fn plant_chain_underlyings(&mut self, prices: impl IntoIterator<Item = (String, f64)>) {
        self.snapshot.chain_underlyings = Arc::new(prices.into_iter().collect());
        self.options_at = Some((self.snapshot.revision, self.chains.version()));
    }

    /// What the tab draws.
    pub fn snapshot(&self) -> IbkrSnapshot {
        self.snapshot.clone()
    }

    /// Moves the page's measurement cache past what it last saw.
    fn bump(&mut self) {
        self.snapshot.revision = self.snapshot.revision.wrapping_add(1);
    }

    /// Plants a statement, as a fetch that came back does, so a test needs no network. The
    /// statement is not written down: a test's host is never the one the app keeps.
    #[cfg(test)]
    pub fn plant_statement(&mut self, positions: ParsedPositions) {
        self.snapshot.read_at = Some(now_ms());
        self.snapshot.positions = Some(Arc::new(positions));
        self.bump();
    }

    /// Plants the report a fetch would have kept, so a test can draw the data panel without a
    /// network. Like [`Self::plant_statement`], it is not written down.
    #[cfg(test)]
    pub fn plant_report(&mut self, report: Report) {
        self.snapshot.report = Some(Arc::new(report));
        self.bump();
    }

    /// Plants the dollars the app's rate service made of the statement's figure, so a test draws the
    /// second figure without a network.
    #[cfg(test)]
    pub fn plant_nav_usd(&mut self, usd: NavInUsd) {
        self.snapshot.nav_usd = Some(usd);
    }

    /// The query id, saved as typed. An empty one is a statement that cannot be asked for, which
    /// [`Self::refresh`] says.
    pub fn set_query_id(&mut self, text: &str) {
        let query_id = text.trim().to_owned();
        if query_id == self.snapshot.query_id {
            return;
        }
        self.save_setting(QUERY_ID, &query_id);
        self.snapshot.query_id = query_id;
        self.snapshot.problem = None;
    }

    /// Saves the columns the user chose for `section`'s raw table. Kept under their own setting,
    /// so forgetting the statement does not lose them.
    pub fn set_column_choices(&mut self, section: &str, choices: SectionColumns) {
        let mut data = (*self.snapshot.data_columns).clone();
        data.set_section(section, choices);
        self.save_setting(DATA_COLUMNS, &data);
        self.snapshot.data_columns = Arc::new(data);
        self.bump();
    }

    /// Saves the rules that put marks on a chart. The built-ins are merged back in first, so a
    /// stored set that lost one still has it.
    pub fn set_rules(&mut self, rules: crate::model::RuleSet) {
        let rules = rules.normalized();
        self.save_setting(RULES, &rules);
        self.snapshot.rules = Arc::new(rules);
        self.bump();
    }

    /// Saves whether the account's positions are kept in a watchlist, and on which provider their
    /// tickers are looked up. The list itself is made and removed by [`Self::sync_watchlist`].
    pub fn set_watchlist(&mut self, prefs: WatchlistPrefs) {
        if prefs == self.snapshot.watchlist {
            return;
        }
        self.snapshot.watchlist = prefs;
        self.snapshot.watchlist_fallback = false;
        self.watchlist_fallback_revision = None;
        self.snapshot.watchlist_problem = None;
        self.save_setting(WATCHLIST, &prefs);
        // The answers, and the statement revision they were written at, belong to the old
        // choices: the next frame checks the statement again.
        self.lookups = Lookups::default();
    }

    /// Keeps the watchlist the account's positions are shown in saying what the statement holds.
    /// Called once a frame with the store the sidebar draws from: it costs a compare until the
    /// statement changes, and a lookup is made on the provider's own workers.
    pub fn sync_watchlist(&mut self, watchlists: &mut WatchlistStore) {
        let prefs = self.snapshot.watchlist;
        // Nothing to follow: the token is removed (which forgets the statement) or the feature is
        // off. The list goes with it, since nothing can keep it in step any more.
        let Some(positions) = self.snapshot.positions.clone().filter(|_| prefs.enabled) else {
            self.lookups = Lookups::default();
            if watchlists.remove_generated() {
                self.snapshot.watchlist_problem = None;
            }
            return;
        };
        // A statement read after the fallback is a new chance for the chosen provider: a key
        // saved since then moves the list back to it.
        if self
            .watchlist_fallback_revision
            .is_some_and(|at| at != self.snapshot.revision)
            && self.lookups.pending.is_none()
        {
            self.watchlist_fallback_revision = None;
            self.lookups = Lookups::default();
        }
        // The provider the list is kept on: the choice, or Yahoo while the chosen one is unavailable
        // (the fallback below). A choice the person changes starts this over in `set_watchlist`.
        if self.lookups.source.is_none() {
            self.lookups = Lookups::of(prefs.source);
        }
        if let Some(pending) = &mut self.lookups.pending {
            match pending.poll() {
                // Still checking. The list keeps what it has.
                None => return,
                Some(answers) => {
                    self.lookups.pending = None;
                    let mut failed = None;
                    for (ticker, answer) in answers {
                        match answer {
                            Ok(listing) => {
                                self.lookups.answers.insert(ticker, listing);
                            }
                            Err(error) => failed = Some(error),
                        }
                    }
                    // A ticker that could not be checked is not a ticker that does not exist: the
                    // rows wait for the retry rather than leave the list.
                    if let Some(error) = failed {
                        // The chosen provider needs a key that is not saved, or the IBKR program is
                        // not running/signed in: keep the list on Yahoo Finance, which needs
                        // neither. The choice stays saved, and a later statement read tries it
                        // again once the key or connection is there.
                        let unavailable = (error.missing_key() == Some(DataSource::Alpaca)
                            && self.lookups.source == Some(DataSource::Alpaca))
                            || (self.lookups.source == Some(DataSource::Ibkr)
                                && matches!(
                                    error.kind,
                                    degenview_market::error::ErrorKind::NotListening
                                        | degenview_market::error::ErrorKind::SignedOut
                                ));
                        if unavailable {
                            self.lookups = Lookups::of(DataSource::Yahoo);
                            self.snapshot.watchlist_fallback = true;
                            self.watchlist_fallback_revision = Some(self.snapshot.revision);
                            self.snapshot.watchlist_problem = None;
                            return;
                        }
                        self.lookups.retry_at_ms = Some(now_ms().saturating_add(LOOKUP_RETRY_MS));
                        self.snapshot.watchlist_problem = Some(lookup_problem(&error));
                        return;
                    }
                    self.lookups.retry_at_ms = None;
                    self.snapshot.watchlist_problem = None;
                    // The chosen provider answered: a key was saved since the fallback.
                    if self.lookups.source == Some(prefs.source) {
                        self.snapshot.watchlist_fallback = false;
                    }
                }
            }
        }
        // The list is written only when the statement or the choices changed — or when it was
        // taken away from under it (the store replaced by iCloud's copy, say), which is not a
        // statement's change but still leaves nothing to follow the account.
        if self.lookups.applied == Some((self.snapshot.revision, prefs))
            && watchlists.generated().is_some()
        {
            return;
        }
        let source = self.lookups.source.unwrap_or(prefs.source);
        let candidates = positions::candidates(&positions, source);
        let missing: Vec<String> = candidates
            .iter()
            .filter(|candidate| !self.lookups.answers.contains_key(&candidate.symbol))
            .map(|candidate| candidate.symbol.clone())
            .collect();
        if !missing.is_empty() {
            if self.lookups.retry_at_ms.is_some_and(|at| now_ms() < at) {
                return;
            }
            let lookup = self.lookup;
            self.lookups.pending = Some(work_queue::start_for(source, None, move || {
                missing
                    .into_iter()
                    .map(|ticker| {
                        let answer = lookup(source, &ticker);
                        (ticker, answer)
                    })
                    .collect()
            }));
            return;
        }
        let rows: Vec<WatchlistInstrument> = candidates
            .iter()
            .filter_map(|candidate| {
                let listing = self
                    .lookups
                    .answers
                    .get(&candidate.symbol)
                    .and_then(Option::as_ref)?;
                let name = if listing.company.trim().is_empty() {
                    candidate.name.as_str()
                } else {
                    listing.company.as_str()
                };
                Some(WatchlistInstrument::for_stock(
                    source,
                    &candidate.symbol,
                    name,
                ))
            })
            .collect();
        // The contracts held go after the shares and their underlyings. A contract is added only
        // for an underlying the app charts, since that is the market its prices come from: an
        // index option (SPX) has no stock row here, so its contract has none either.
        let resolved: HashSet<String> = candidates
            .iter()
            .filter(|candidate| {
                self.lookups
                    .answers
                    .get(&candidate.symbol)
                    .is_some_and(Option::is_some)
            })
            .map(|candidate| market_key(&candidate.symbol))
            .collect();
        let mut rows = rows;
        for contract in positions::contracts(&positions) {
            let charted = option::parse(&contract.symbol)
                .is_some_and(|contract| resolved.contains(&market_key(&contract.root)));
            if charted {
                rows.push(WatchlistInstrument::for_contract(source, &contract.symbol));
            }
        }
        // Recorded before the write: a store that refuses it says so, and a statement read again
        // is not a reason to hammer it every frame.
        self.lookups.applied = Some((self.snapshot.revision, prefs));
        self.snapshot.watchlist_problem = watchlists
            .sync_generated(tr!("IBKR Positions"), rows)
            .err()
            .map(|_| tr!("Your positions could not be saved to a watchlist.").to_owned());
    }

    /// The Flex token, saved to the secret store. An empty one removes it.
    pub fn set_token(&mut self, text: &str) {
        let written = self.tokens.save(text);
        self.keep(written, false);
    }

    /// Removes the saved token, which is the Settings card's Remove button. The statement read
    /// with it is forgotten too: without the token it cannot be read again, and charts should not
    /// keep showing an account the user has disconnected. A store that refuses the removal keeps
    /// both, since the token is still stored.
    pub fn remove_token(&mut self) {
        let removed = self.tokens.remove();
        if removed.is_ok() {
            self.forget_statement();
        }
        self.keep(removed, true);
    }

    /// Forgets the statement last read, in memory and on disk, so the tab shows its empty state and
    /// no chart draws the account's marks.
    fn forget_statement(&mut self) {
        self.pending = None;
        self.snapshot.positions = None;
        self.snapshot.report = None;
        self.snapshot.nav_usd = None;
        self.bump();
        self.snapshot.read_at = None;
        self.snapshot.reading = false;
        if let Ok(store) = self.store.lock() {
            // A setting that cannot be removed is left for the next start; the memory copy is gone.
            let _ = store.remove_setting(STATEMENT);
            let _ = store.remove_setting(REPORT);
        }
    }

    /// Publishes the result of touching the secret store: whether a token is saved now, and what
    /// went wrong when the store refused. `removing` says which of the two was tried, for the
    /// sentence that reports a refusal.
    fn keep(&mut self, result: Result<(), SecretStoreError>, removing: bool) {
        match result {
            Ok(()) => {
                self.snapshot.token_saved = self.tokens.is_configured();
                self.snapshot.token_problem = None;
                self.snapshot.problem = None;
            }
            Err(error) => {
                let error = error.to_string();
                self.snapshot.token_problem = Some(if removing {
                    tr!("The token could not be removed: {error}", error = error)
                } else {
                    tr!("The token could not be saved: {error}", error = error)
                });
            }
        }
    }

    /// Asks IBKR for a statement of the saved query. Nothing happens while one is being built: IBKR
    /// builds one per request, and a second request would only be refused.
    pub fn refresh(&mut self, notify: Notify) {
        if self.pending.is_some() {
            return;
        }
        // The page's greeks and playbook are as fresh as the statement's chains: the next frame
        // that draws asks for them again.
        self.chains.clear();
        // Recorded before the checks so a failed attempt waits five minutes like an answered one.
        self.snapshot.last_attempt_ms = Some(now_ms());
        if self.snapshot.query_id.trim().is_empty() {
            self.snapshot.problem = Some(
                tr!(
                    "Set the Flex query id first: it is the number beside the query on IBKR's site."
                )
                .to_owned(),
            );
            return;
        }
        let Some(token) = self.tokens.token() else {
            self.snapshot.token_saved = false;
            self.snapshot.problem = Some(
                tr!(
                    "Set the Flex Web Service token first: IBKR's site shows it under Flex Web \
                     Service configuration."
                )
                .to_owned(),
            );
            return;
        };
        let query_id = self.snapshot.query_id.clone();
        let fx = self.fx.clone();
        self.snapshot.reading = true;
        self.snapshot.problem = None;
        self.pending = Some(work_queue::STATEMENTS.start(Some(notify), move || {
            let result = ibkr::fetch_statement(&token, &query_id);
            // The dollars are the app's own conversion of the statement's figure, made here on the
            // worker: the frame that publishes the statement then waits for nothing, and a rate that
            // cannot be read costs the dollar line, never the statement.
            let usd = result
                .as_ref()
                .ok()
                .and_then(|fetched| nav_in_usd(fx.as_ref(), fetched.positions.nav.as_ref()));
            (result, usd)
        }));
    }

    /// Asks for the option chains the page's cards read their greeks from, while the page draws.
    /// A page that stops drawing starts nothing new, and a statement with no open contracts asks
    /// for nothing.
    pub fn demand_chains(&mut self) {
        #[cfg(test)]
        if self.chains_disabled {
            return;
        }
        let contracts = self
            .snapshot
            .positions
            .as_deref()
            .map(options::held_contracts)
            .unwrap_or_default();
        self.chains.demand(&contracts, now_ms());
        self.publish_options();
    }

    /// Publishes a statement that arrived, and says what went wrong with one that did not. The
    /// statement already read stays on screen after a failure: it is still what the account held,
    /// and its date says how old it is.
    pub fn tick(&mut self) {
        self.poll_statement();
        self.chains.poll(now_ms());
        self.publish_options();
    }

    /// The chain figures the IBKR page draws, rebuilt only when the statement or a chain answer
    /// changed: each contract's implied volatility for the greeks, and its last price for the
    /// playbook.
    fn publish_options(&mut self) {
        let at = (self.snapshot.revision, self.chains.version());
        if self.options_at == Some(at) {
            return;
        }
        let contracts = self
            .snapshot
            .positions
            .as_deref()
            .map(options::held_contracts)
            .unwrap_or_default();
        self.snapshot.implied_vols = Arc::new(self.chains.volatilities(&contracts));
        self.snapshot.option_prices = Arc::new(self.chains.prices(&contracts));
        self.snapshot.chain_underlyings = Arc::new(self.chains.underlyings());
        self.options_at = Some(at);
    }

    fn poll_statement(&mut self) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        let Some(result) = pending.poll() else {
            return;
        };
        self.pending = None;
        self.snapshot.reading = false;
        match result {
            (Ok(fetched), nav_usd) => {
                let read_at = now_ms();
                self.save_setting(
                    STATEMENT,
                    &CachedStatement {
                        version: STATEMENT_VERSION,
                        read_at,
                        positions: fetched.positions.clone(),
                        nav_usd: nav_usd.clone(),
                    },
                );
                // The report is written beside the typed statement, never instead of it: the two
                // are read independently at the next start, so one that cannot be read costs only
                // its own piece of the page.
                self.save_setting(
                    REPORT,
                    &CachedReport {
                        report: fetched.report.clone(),
                    },
                );
                self.snapshot.positions = Some(Arc::new(fetched.positions));
                self.snapshot.report = Some(Arc::new(fetched.report));
                self.snapshot.nav_usd = nav_usd;
                self.snapshot.read_at = Some(read_at);
                self.snapshot.problem = None;
                self.bump();
            }
            (Err(error), _) => self.snapshot.problem = Some(problem_sentence(&error)),
        }
    }

    fn save_setting<T: Serialize>(&self, key: &str, value: &T) {
        if let Ok(store) = self.store.lock() {
            // A setting that cannot be written costs the user the typing, not the session: the
            // value stays in memory, and the next save tries again.
            let _ = store.set_setting(key, value);
        }
    }
}

/// An app with no rate to read, which is what a test's host is given: the page draws the statement's
/// own figure, and no dollars, exactly as it does when a provider cannot be reached.
#[cfg(test)]
pub fn no_rates() -> Arc<dyn PortfolioFxRates> {
    use crate::service::fx::Conversion;
    use std::collections::HashMap;

    struct NoRates;

    impl PortfolioFxRates for NoRates {
        fn conversion(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: Option<i64>,
        ) -> Result<Conversion, String> {
            Err("no rates".to_owned())
        }

        fn conversions(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: &[i64],
        ) -> HashMap<i64, Result<Conversion, String>> {
            HashMap::new()
        }
    }
    Arc::new(NoRates)
}

/// The statement's figure in dollars, as the app's rate service converts it: `None` for an account
/// already kept in dollars, which has nothing to convert, for a currency the app does not know, and
/// for a rate that could not be read. The statement's own figure is the fact the page states; the
/// dollars are the estimate that is left out rather than shown wrong.
fn nav_in_usd(fx: &dyn PortfolioFxRates, nav: Option<&Nav>) -> Option<NavInUsd> {
    let nav = nav?;
    let from = PortfolioCurrency::from_code(&nav.currency)?;
    if from == PortfolioCurrency::Usd {
        return None;
    }
    // The statement's own report date, or the last business day before it: never the week-wide
    // fallback the portfolio's history uses.
    let report_date = nav.report_date?;
    let conversion = fx
        .strict_conversion(from, PortfolioCurrency::Usd, report_date)
        .ok()?;
    Some(NavInUsd {
        total: nav.total * conversion.rate,
        rate: conversion.rate,
        rate_ms: conversion.observation_ms,
    })
}

/// Why the statement's tickers could not be checked, in the language in use: a provider without
/// its key says so, since that is the one the person can do something about.
fn lookup_problem(error: &ProviderError) -> String {
    match error.missing_key() {
        Some(DataSource::Alpaca) => {
            tr!("Add an Alpaca key in Settings ▸ Alpaca, or look the tickers up on Yahoo Finance.")
                .to_owned()
        }
        _ => tr!("The positions' tickers could not be checked. Trying again shortly.").to_owned(),
    }
}

/// What went wrong, in the language in use. IBKR's own words are quoted, not translated.
fn problem_sentence(error: &FlexError) -> String {
    match error {
        FlexError::Refused { code, message } => tr!(
            "IBKR refused the request: {message} (code {code}). Check the Flex token and the query \
             id, and that the query reads CSV.",
            message = message.trim(),
            code = code.as_deref().unwrap_or("-")
        ),
        FlexError::StillBuilding => {
            tr!("IBKR is still building the statement. Try again shortly.").to_owned()
        }
        FlexError::XmlStatement => tr!(
            "IBKR sent the statement in the XML format. This app reads the CSV format: set the \
             query's format to CSV on IBKR's site."
        )
        .to_owned(),
        FlexError::Unreadable => tr!("IBKR's answer could not be read. Try again.").to_owned(),
        FlexError::Network(_) => tr!("IBKR could not be reached. Check the connection.").to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::fx::Conversion;
    use crate::service::keychain::api_keys::{KeyBackend, MemoryBackend};
    use crate::service::keychain::webhook_secrets::Scope;
    use crate::store::Store;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// The rates a statement's figure is converted with, and nothing for a currency it has no rate
    /// for: what the app's own service answers, without the network.
    struct FixedFx {
        rate: f64,
        observed_ms: i64,
    }

    impl PortfolioFxRates for FixedFx {
        fn conversion(
            &self,
            from: PortfolioCurrency,
            to: PortfolioCurrency,
            on: Option<i64>,
        ) -> Result<Conversion, String> {
            if from == to {
                return Ok(Conversion {
                    rate: 1.0,
                    observation_ms: on.unwrap_or(self.observed_ms),
                    is_cached: false,
                });
            }
            if from == PortfolioCurrency::Eur && to == PortfolioCurrency::Usd {
                return Ok(Conversion {
                    rate: self.rate,
                    observation_ms: self.observed_ms,
                    is_cached: false,
                });
            }
            Err("no rate".to_owned())
        }

        fn conversions(
            &self,
            _: PortfolioCurrency,
            _: PortfolioCurrency,
            _: &[i64],
        ) -> HashMap<i64, Result<Conversion, String>> {
            HashMap::new()
        }
    }

    /// The account the sample statement describes: euros, at the day the market last fixed a rate.
    fn euros() -> Nav {
        Nav {
            account: "U17754834".to_owned(),
            currency: "EUR".to_owned(),
            total: 86_127.71,
            cash: Some(24_915.03),
            stocks: Some(48_205.19),
            options: Some(-5_095.92),
            // The sample statement's Bonds row, which is a figure of none for an account with no
            // bonds in it.
            bonds: Some(0.0),
            report_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z"),
        }
    }

    /// The dollars are the app's conversion of the statement's own figure, and the caption's day is
    /// the rate's: the euro figure stays the fact the page states.
    #[test]
    fn the_statement_figure_is_converted_at_the_rate_of_its_own_day() {
        let fx = FixedFx {
            rate: 1.0836,
            observed_ms: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                .expect("a day"),
        };
        let usd = nav_in_usd(&fx, Some(&euros())).expect("the rate is there");
        assert!((usd.total - 93_327.99).abs() < 0.01, "{usd:#?}");
        assert_eq!(usd.rate, 1.0836);
        assert_eq!(
            usd.rate_ms,
            degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z").expect("a day")
        );
    }

    /// A rate the app cannot read costs the dollar figure, never the statement's own: the page draws
    /// the euros it was given.
    #[test]
    fn a_rate_that_cannot_be_read_leaves_the_statement_figure_alone() {
        assert_eq!(nav_in_usd(no_rates().as_ref(), Some(&euros())), None);
    }

    /// The host asks for the strict rate: the statement date's own or the last business day before
    /// it, never whatever the portfolio's ordinary conversion would fall back to.
    #[test]
    fn the_statement_estimate_uses_the_strict_conversion() {
        struct StrictFx {
            ordinary_ms: i64,
            strict_ms: i64,
        }

        impl PortfolioFxRates for StrictFx {
            fn conversion(
                &self,
                from: PortfolioCurrency,
                to: PortfolioCurrency,
                on: Option<i64>,
            ) -> Result<Conversion, String> {
                if from == to {
                    return Ok(Conversion {
                        rate: 1.0,
                        observation_ms: on.unwrap_or(self.ordinary_ms),
                        is_cached: false,
                    });
                }
                Ok(Conversion {
                    rate: 1.0,
                    observation_ms: self.ordinary_ms,
                    is_cached: true,
                })
            }

            fn conversions(
                &self,
                _: PortfolioCurrency,
                _: PortfolioCurrency,
                _: &[i64],
            ) -> HashMap<i64, Result<Conversion, String>> {
                HashMap::new()
            }

            fn strict_conversion(
                &self,
                from: PortfolioCurrency,
                to: PortfolioCurrency,
                _: i64,
            ) -> Result<Conversion, String> {
                if from == to {
                    return Ok(Conversion {
                        rate: 1.0,
                        observation_ms: self.strict_ms,
                        is_cached: false,
                    });
                }
                Ok(Conversion {
                    rate: 1.0836,
                    observation_ms: self.strict_ms,
                    is_cached: false,
                })
            }
        }

        let fx = StrictFx {
            ordinary_ms: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                .expect("a day"),
            strict_ms: degenview_market_core::calendar::parse_iso8601("2026-12-04T00:00:00Z")
                .expect("a day"),
        };
        let usd = nav_in_usd(&fx, Some(&euros())).expect("the strict rate is there");
        assert_eq!(
            usd.rate, 1.0836,
            "the ordinary fallback's rate was not used"
        );
        assert_eq!(usd.rate_ms, fx.strict_ms);
    }

    /// A cached estimate whose rate is older than the statement's last business day is not the
    /// statement's estimate: it is dropped at load, and a refresh works out the right one.
    #[test]
    fn a_cached_estimate_older_than_the_last_business_day_is_dropped() {
        let store = store();
        let mut monday = euros();
        monday.report_date = degenview_market_core::calendar::parse_iso8601("2026-12-07T00:00:00Z");
        store
            .lock()
            .expect("the store")
            .set_setting(
                STATEMENT,
                &CachedStatement {
                    version: STATEMENT_VERSION,
                    read_at: 1,
                    positions: ParsedPositions {
                        nav: Some(monday),
                        ..ParsedPositions::default()
                    },
                    // The Wednesday before a Monday that falls back to Friday: the old week-wide
                    // cache would have used it, the strict rule must not.
                    nav_usd: Some(NavInUsd {
                        total: 93_327.99,
                        rate: 1.0836,
                        rate_ms: degenview_market_core::calendar::parse_iso8601(
                            "2026-12-02T00:00:00Z",
                        )
                        .expect("a day"),
                    }),
                },
            )
            .expect("a written statement");

        let host = IbkrHost::new(store, saved_tokens(), no_rates());
        let snapshot = host.snapshot();
        assert!(snapshot.positions.is_some(), "{snapshot:#?}");
        assert_eq!(
            snapshot.nav_usd, None,
            "the stale estimate is dropped, not drawn"
        );
    }

    /// Friday's rate is the Monday statement's last business day, so a cached estimate at it stands.
    #[test]
    fn a_cached_estimate_at_the_last_business_day_is_kept() {
        let store = store();
        let mut monday = euros();
        monday.report_date = degenview_market_core::calendar::parse_iso8601("2026-12-07T00:00:00Z");
        let usd = NavInUsd {
            total: 93_327.99,
            rate: 1.0836,
            rate_ms: degenview_market_core::calendar::parse_iso8601("2026-12-04T00:00:00Z")
                .expect("a day"),
        };
        store
            .lock()
            .expect("the store")
            .set_setting(
                STATEMENT,
                &CachedStatement {
                    version: STATEMENT_VERSION,
                    read_at: 1,
                    positions: ParsedPositions {
                        nav: Some(monday),
                        ..ParsedPositions::default()
                    },
                    nav_usd: Some(usd.clone()),
                },
            )
            .expect("a written statement");

        let host = IbkrHost::new(store, saved_tokens(), no_rates());
        assert_eq!(host.snapshot().nav_usd, Some(usd));
    }

    /// Automatic refreshes are due at once, then once every five minutes measured from the last
    /// attempt; a failed attempt waits as long, and a reading, disconnected or half-set-up host
    /// asks nothing.
    #[test]
    fn an_automatic_refresh_waits_five_minutes_from_the_last_attempt() {
        let mut snapshot = IbkrSnapshot {
            query_id: "123456".to_owned(),
            token_saved: true,
            ..IbkrSnapshot::default()
        };
        assert!(snapshot.auto_refresh_due(1_000), "nothing has been tried");
        snapshot.last_attempt_ms = Some(1_000);
        assert!(!snapshot.auto_refresh_due(1_000 + AUTO_REFRESH_INTERVAL_MS - 1));
        assert!(
            snapshot.auto_refresh_due(1_000 + AUTO_REFRESH_INTERVAL_MS),
            "five minutes later"
        );
        // A failed attempt leaves the same stamp: it still waits five minutes.
        assert!(!snapshot.auto_refresh_due(1_000 + AUTO_REFRESH_INTERVAL_MS - 1));

        snapshot.reading = true;
        assert!(
            !snapshot.auto_refresh_due(1_000 + 2 * AUTO_REFRESH_INTERVAL_MS),
            "one is already running"
        );
        snapshot.reading = false;
        snapshot.token_saved = false;
        assert!(
            !snapshot.auto_refresh_due(1_000 + 2 * AUTO_REFRESH_INTERVAL_MS),
            "there is no token to read with"
        );
        snapshot.token_saved = true;
        snapshot.query_id = "  ".to_owned();
        assert!(
            !snapshot.auto_refresh_due(1_000 + 2 * AUTO_REFRESH_INTERVAL_MS),
            "there is no query to ask for"
        );
    }

    /// An account kept in dollars has nothing to convert, and a currency the app cannot convert is
    /// not read as dollars: either way there is no second figure to draw.
    #[test]
    fn only_a_currency_the_app_can_convert_gets_a_second_figure() {
        let fx = FixedFx {
            rate: 1.0836,
            observed_ms: 0,
        };
        let mut dollars = euros();
        dollars.currency = "USD".to_owned();
        assert_eq!(nav_in_usd(&fx, Some(&dollars)), None);
        let mut kronor = euros();
        kronor.currency = "SEK".to_owned();
        assert_eq!(nav_in_usd(&fx, Some(&kronor)), None);
        assert_eq!(nav_in_usd(&fx, None), None);
    }

    /// What is written down keeps the dollars it was converted to, so a restart draws both figures
    /// without asking the market again — and a statement written down before they existed still reads.
    #[test]
    fn a_stored_statement_keeps_the_dollars_it_was_written_with() {
        let cached = CachedStatement {
            version: STATEMENT_VERSION,
            read_at: 1,
            positions: ParsedPositions::default(),
            nav_usd: Some(NavInUsd {
                total: 93_327.99,
                rate: 1.0836,
                rate_ms: 1_796_169_600_000,
            }),
        };
        let stored = serde_json::to_string(&cached).expect("a stored statement");
        let back: CachedStatement = serde_json::from_str(&stored).expect("a stored statement");
        assert_eq!(back.nav_usd, cached.nav_usd);
        assert_eq!(back.version, STATEMENT_VERSION);
        let older = r#"{"read_at": 1, "positions": {"positions": [], "skipped": [],
            "unreadable": 0, "sections": []}}"#;
        let back: CachedStatement = serde_json::from_str(older).expect("a statement stored before");
        assert_eq!(back.nav_usd, None);
        assert_eq!(
            back.version, 0,
            "a statement stored before the field has none"
        );
    }

    /// The report a statement was read from carries the rows the old typed reader dropped: a long
    /// option named by columns and the rate to the account's currency. A statement cached before
    /// those were kept is re-read from it at the next start, with no fetch, and keeps its read time
    /// and dollars.
    #[test]
    fn a_statement_older_than_the_reader_is_re_read_from_its_report() {
        let store = store();
        let older = r#"{
            "read_at": 1796169600000,
            "positions": {"positions": [], "long_options": [], "skipped": [],
                "unreadable": 0, "sections": ["Open Positions"]},
            "nav_usd": {"total": 93327.99, "rate": 1.0836, "rate_ms": 1796169600000}
        }"#;
        let cached: CachedStatement = serde_json::from_str(older).expect("a snapshot");
        assert_eq!(cached.version, 0);
        assert!(cached.positions.long_options.is_empty());
        store
            .lock()
            .expect("the store")
            .set_setting(STATEMENT, &cached)
            .expect("a written statement");
        store
            .lock()
            .expect("the store")
            .set_setting(
                REPORT,
                &CachedReport {
                    report: long_option_report(),
                },
            )
            .expect("a written report");

        let host = IbkrHost::new(store.clone(), saved_tokens(), crate::host::ibkr::no_rates());
        let snapshot = host.snapshot();
        let positions = snapshot.positions.expect("the statement is shown");
        assert_eq!(positions.long_options.len(), 1, "{positions:#?}");
        assert_eq!(positions.long_options[0].symbol, "GRAB  271217C00004500");
        assert_eq!(positions.long_options[0].fx_rate_to_base, Some(0.91));
        assert_eq!(snapshot.read_at, Some(1_796_169_600_000));
        assert_eq!(snapshot.nav_usd.expect("the dollars").total, 93_327.99);

        // What was written down is current, so the next start reads it as it is.
        let stored = store
            .lock()
            .expect("the store")
            .setting::<CachedStatement>(STATEMENT)
            .expect("a stored statement");
        assert_eq!(stored.version, STATEMENT_VERSION);
        assert_eq!(stored.positions.long_options.len(), 1);
    }

    /// A statement already written by this reader is not re-read, even when its report would say
    /// something else: the typed statement is what the app read and showed.
    #[test]
    fn a_current_statement_is_not_re_read_from_its_report() {
        let store = store();
        store
            .lock()
            .expect("the store")
            .set_setting(
                STATEMENT,
                &CachedStatement {
                    version: STATEMENT_VERSION,
                    read_at: 1,
                    positions: ParsedPositions::default(),
                    nav_usd: None,
                },
            )
            .expect("a written statement");
        store
            .lock()
            .expect("the store")
            .set_setting(
                REPORT,
                &CachedReport {
                    report: long_option_report(),
                },
            )
            .expect("a written report");

        let host = IbkrHost::new(store, saved_tokens(), crate::host::ibkr::no_rates());
        let positions = host.snapshot().positions.expect("the statement is shown");
        assert!(
            positions.long_options.is_empty(),
            "a current statement is read as it was written: {positions:#?}"
        );
    }

    /// An old statement with no report beside it is left as it is: a start never asks IBKR by
    /// itself, and there is nothing else to read it from.
    #[test]
    fn an_old_statement_without_a_report_is_left_alone() {
        let store = store();
        let older = r#"{
            "read_at": 1,
            "positions": {"positions": [], "skipped": [], "unreadable": 0,
                "sections": ["Open Positions"]}
        }"#;
        let cached: CachedStatement = serde_json::from_str(older).expect("a snapshot");
        store
            .lock()
            .expect("the store")
            .set_setting(STATEMENT, &cached)
            .expect("a written statement");

        let host = IbkrHost::new(store.clone(), saved_tokens(), crate::host::ibkr::no_rates());
        assert!(host.snapshot().positions.is_some());
        let stored = store
            .lock()
            .expect("the store")
            .setting::<CachedStatement>(STATEMENT)
            .expect("a stored statement");
        assert_eq!(
            stored.version, 0,
            "nothing wrote a version it could not read"
        );
    }

    /// The report of one open long option, as the delivery wrote it: a plain ticker with the
    /// contract's fields beside it, and the row's rate to the account's currency.
    fn long_option_report() -> Report {
        use degenview_broker_core::{Cell, Section};
        Report {
            sections: vec![Section {
                name: "Open Positions".to_owned(),
                columns: [
                    "Account ID",
                    "Asset Category",
                    "Symbol",
                    "Description",
                    "Currency",
                    "Position",
                    "Cost Basis Price",
                    "Mark Price",
                    "Fx Rate To Base",
                    "UnderlyingSymbol",
                    "Strike",
                    "Expiry",
                    "Put/Call",
                ]
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
                rows: vec![vec![
                    Cell::Text("U1234567".to_owned()),
                    Cell::Text("OPT".to_owned()),
                    Cell::Text("GRAB".to_owned()),
                    Cell::Text("GRAB 17DEC27 4.5 C".to_owned()),
                    Cell::Text("USD".to_owned()),
                    Cell::Text("1".to_owned()),
                    Cell::Text("2.35".to_owned()),
                    Cell::Text("2.7".to_owned()),
                    Cell::Text("0.91".to_owned()),
                    Cell::Text("GRAB".to_owned()),
                    Cell::Text("4.5".to_owned()),
                    Cell::Text("2027-12-17".to_owned()),
                    Cell::Text("C".to_owned()),
                ]],
            }],
        }
    }

    /// A store that refuses every write and removal, as the Keychain can.
    struct Refusing;

    impl KeyBackend for Refusing {
        fn read(&self, _: Scope, _: &str) -> Option<String> {
            None
        }
        fn exists(&self, _: Scope, _: &str) -> bool {
            false
        }
        fn write(&self, _: Scope, _: &str, _: &str) -> Result<(), SecretStoreError> {
            Err(SecretStoreError("the keychain refused".to_owned()))
        }
        fn delete(&self, _: Scope, _: &str) -> Result<(), SecretStoreError> {
            Err(SecretStoreError("the keychain refused".to_owned()))
        }
    }

    fn host_with_tokens(tokens: &'static FlexTokenStore) -> IbkrHost {
        let store = Arc::new(Mutex::new(
            Store::open_in_memory().expect("in-memory store"),
        ));
        IbkrHost::new(store, tokens, crate::host::ibkr::no_rates())
    }

    /// A secret store that already holds a token, so a host reads what is written down for it.
    fn saved_tokens() -> &'static FlexTokenStore {
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        tokens.save("TOKEN123").expect("a saved token");
        tokens
    }

    fn store() -> SharedStore {
        Arc::new(Mutex::new(
            Store::open_in_memory().expect("in-memory store"),
        ))
    }

    /// The columns chosen for one section survive a restart, and another section's choices are
    /// kept beside them.
    #[test]
    fn saved_column_choices_survive_a_restart_and_keep_each_section_apart() {
        use crate::model::statement::columns::ColumnChoice;

        let store = store();
        let mut host = IbkrHost::new(store.clone(), saved_tokens(), crate::host::ibkr::no_rates());
        host.set_column_choices(
            "Transaction Fees",
            SectionColumns {
                columns: vec![ColumnChoice {
                    key: "taxamount".to_owned(),
                    name: "TaxAmount".to_owned(),
                    title: Some("Fee".to_owned()),
                    shown: true,
                }],
            },
        );
        host.set_column_choices(
            "Trades",
            SectionColumns {
                columns: vec![ColumnChoice {
                    key: "tradeprice".to_owned(),
                    name: "TradePrice".to_owned(),
                    title: None,
                    shown: false,
                }],
            },
        );

        let reloaded = IbkrHost::new(store, saved_tokens(), crate::host::ibkr::no_rates());
        let data = &reloaded.snapshot().data_columns;
        let fees = data.section("Transaction Fees").expect("the fees section");
        assert_eq!(fees.columns[0].title.as_deref(), Some("Fee"));
        let trades = data.section("Trades").expect("the trades section");
        assert!(!trades.columns[0].shown);
    }

    /// A store that has never had a column chosen starts with none, so the table shows every
    /// column the first time it is opened.
    #[test]
    fn a_store_without_column_choices_starts_empty() {
        let host = host_with_tokens(saved_tokens());
        assert!(host.snapshot().data_columns.sections.is_empty());
    }

    /// A report written down beside its typed statement is shown at the next start, with every
    /// section the query carried.
    #[test]
    fn a_stored_report_is_shown_at_the_next_start() {
        let store = store();
        store
            .lock()
            .expect("the store")
            .set_setting(
                REPORT,
                &CachedReport {
                    report: Report {
                        sections: vec![degenview_broker_core::Section {
                            name: "Cash Transactions".to_owned(),
                            columns: vec!["Amount".to_owned()],
                            rows: Vec::new(),
                        }],
                    },
                },
            )
            .expect("a written report");

        let host = IbkrHost::new(store, saved_tokens(), crate::host::ibkr::no_rates());
        let snapshot = host.snapshot();
        let report = snapshot.report.expect("the report is shown");
        assert_eq!(report.sections[0].name, "Cash Transactions");
    }

    /// A store written before the report existed, or whose report cannot be read, still shows the
    /// typed statement: the two settings are read independently.
    #[test]
    fn a_stored_statement_without_a_report_still_reads() {
        let store = store();
        store
            .lock()
            .expect("the store")
            .set_setting(
                STATEMENT,
                &CachedStatement {
                    version: STATEMENT_VERSION,
                    read_at: 1,
                    positions: ParsedPositions::default(),
                    nav_usd: None,
                },
            )
            .expect("a written statement");

        let host = IbkrHost::new(store, saved_tokens(), crate::host::ibkr::no_rates());
        let snapshot = host.snapshot();
        assert!(snapshot.positions.is_some(), "{snapshot:#?}");
        assert!(snapshot.report.is_none(), "{snapshot:#?}");
    }

    /// A report written down for an account whose token is gone is not shown: nothing is left that
    /// can be read with it.
    #[test]
    fn a_stored_report_without_its_token_is_not_shown() {
        let store = store();
        store
            .lock()
            .expect("the store")
            .set_setting(
                REPORT,
                &CachedReport {
                    report: Report::default(),
                },
            )
            .expect("a written report");

        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        let host = IbkrHost::new(store, tokens, crate::host::ibkr::no_rates());
        assert!(host.snapshot().report.is_none());
    }

    /// The token's store is the Settings page's to report: a token it refused is not a statement
    /// that could not be read.
    #[test]
    fn a_token_the_store_refused_is_a_token_problem_not_a_statement_one() {
        let tokens: &'static FlexTokenStore =
            Box::leak(Box::new(FlexTokenStore::with_backend(Box::new(Refusing))));
        let mut host = host_with_tokens(tokens);
        host.set_token("TOKEN123");
        let snapshot = host.snapshot();
        assert!(!snapshot.token_saved);
        assert!(snapshot.problem.is_none(), "{snapshot:#?}");
        assert!(
            snapshot
                .token_problem
                .as_deref()
                .is_some_and(|problem| problem.contains("could not be saved")),
            "{snapshot:#?}"
        );
    }

    /// A store that saves the token clears the error it may have shown before.
    #[test]
    fn saving_the_token_clears_a_token_problem() {
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        let mut host = host_with_tokens(tokens);
        host.set_token("TOKEN123");
        let snapshot = host.snapshot();
        assert!(snapshot.token_saved);
        assert_eq!(snapshot.token_problem, None);
    }

    /// Removing the token disconnects the account for good: the statement it read, its dollars and
    /// its date are forgotten in memory and on disk, so the tab says there is no statement and no
    /// chart keeps the account's marks.
    #[test]
    fn removing_the_token_forgets_the_statement() {
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        let mut host = host_with_tokens(tokens);
        host.set_token("TOKEN123");
        host.save_setting(
            STATEMENT,
            &CachedStatement {
                version: STATEMENT_VERSION,
                read_at: 1,
                positions: ParsedPositions::default(),
                nav_usd: Some(NavInUsd {
                    total: 93_327.99,
                    rate: 1.0836,
                    rate_ms: 1_796_169_600_000,
                }),
            },
        );
        host.plant_statement(ParsedPositions::default());
        host.plant_report(Report::default());
        host.plant_nav_usd(NavInUsd {
            total: 93_327.99,
            rate: 1.0836,
            rate_ms: 1_796_169_600_000,
        });
        let store = host.store.clone();

        host.remove_token();

        let snapshot = host.snapshot();
        assert!(!snapshot.token_saved);
        assert!(snapshot.positions.is_none(), "{snapshot:#?}");
        assert!(snapshot.report.is_none(), "{snapshot:#?}");
        assert_eq!(snapshot.nav_usd, None);
        assert_eq!(snapshot.read_at, None);
        assert!(
            store
                .lock()
                .expect("the store")
                .setting::<CachedStatement>(STATEMENT)
                .is_none(),
            "the statement was still written down"
        );
        assert!(
            store
                .lock()
                .expect("the store")
                .setting::<CachedReport>(REPORT)
                .is_none(),
            "the report was still written down"
        );
        let reloaded = IbkrHost::new(store, tokens, crate::host::ibkr::no_rates());
        assert!(
            reloaded.snapshot().positions.is_none(),
            "the statement came back at the next start"
        );
    }

    /// A statement written down before its token was removed is not shown: nothing can be read with
    /// an account that is no longer connected.
    #[test]
    fn a_statement_without_its_token_is_not_shown() {
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        let store = Arc::new(Mutex::new(
            Store::open_in_memory().expect("in-memory store"),
        ));
        store
            .lock()
            .expect("the store")
            .set_setting(
                STATEMENT,
                &CachedStatement {
                    version: STATEMENT_VERSION,
                    read_at: 1,
                    positions: ParsedPositions::default(),
                    nav_usd: None,
                },
            )
            .expect("a written statement");
        let host = IbkrHost::new(store, tokens, crate::host::ibkr::no_rates());
        assert!(host.snapshot().positions.is_none());
    }

    #[test]
    fn the_first_read_is_wanted_once_both_halves_are_set_and_nothing_was_read() {
        let mut snapshot = IbkrSnapshot::default();
        assert!(!snapshot.wants_initial_refresh(), "nothing is set up");
        snapshot.query_id = "123456".to_owned();
        assert!(
            !snapshot.wants_initial_refresh(),
            "there is no token to read with"
        );
        snapshot.token_saved = true;
        assert!(snapshot.wants_initial_refresh());
        snapshot.reading = true;
        assert!(!snapshot.wants_initial_refresh(), "one is already running");
        snapshot.reading = false;
        snapshot.positions = Some(Arc::new(ParsedPositions::default()));
        assert!(
            !snapshot.wants_initial_refresh(),
            "a statement is already on screen"
        );
    }

    /// A store that will not let go of the token still has it, so the statement stays: the account
    /// is not disconnected.
    #[test]
    fn a_token_the_store_would_not_remove_keeps_the_statement() {
        let tokens: &'static FlexTokenStore =
            Box::leak(Box::new(FlexTokenStore::with_backend(Box::new(Refusing))));
        let mut host = host_with_tokens(tokens);
        host.plant_statement(ParsedPositions::default());
        host.remove_token();
        assert!(host.snapshot().positions.is_some());
        assert!(host.snapshot().token_problem.is_some());
    }

    // MARK: The positions watchlist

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

    fn sold(underlying: &str) -> SoldOption {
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
            closed_at_ms: None,
            bought_back: None,
        }
    }

    /// The chain a test's fetch answers with: the sold call under `NU` at 42% volatility.
    fn chain_with_volatility(
        _: &str,
        _: i64,
    ) -> Result<degenview_market::venue::options::OptionChain, ProviderError> {
        use degenview_market::venue::options::{OptionChain, OptionQuote};
        Ok(OptionChain {
            underlying: "NU".into(),
            underlying_price: Some(14.0),
            expiries: Vec::new(),
            expiry: None,
            calls: vec![OptionQuote {
                symbol: "NU260116C00200000".into(),
                strike: 200.0,
                last: Some(1.0),
                bid: Some(0.9),
                ask: Some(1.1),
                volume: None,
                open_interest: None,
                implied_volatility: Some(0.42),
                in_the_money: false,
            }],
            puts: Vec::new(),
        })
    }

    /// The chain answer reaches the page's map of implied volatilities, by the normalized symbol
    /// the cards look it up with.
    #[test]
    fn an_option_chain_answer_publishes_its_implied_volatility() {
        let mut host = host_with_tokens(saved_tokens()).with_chain_lookup(chain_with_volatility);
        host.plant_statement(ParsedPositions {
            options: vec![sold("NU")],
            ..ParsedPositions::default()
        });
        host.demand_chains();
        work_queue::wait_until("the option chain", || {
            host.tick();
            host.snapshot()
                .implied_vols
                .contains_key("NU260116C00200000")
        });
        assert_eq!(
            host.snapshot().implied_vols.get("NU260116C00200000"),
            Some(&0.42)
        );
        assert_eq!(
            host.snapshot().option_prices.get("NU260116C00200000"),
            Some(&1.0)
        );
        assert_eq!(host.snapshot().chain_underlyings.get("NU"), Some(&14.0));
    }

    /// A provider that lists three US tickers and nothing else; `DOWN` is a ticker it cannot
    /// answer for at all.
    fn fake_lookup(_: DataSource, ticker: &str) -> Lookup {
        let listed = |company: &str| {
            Ok(Some(StockListing {
                company: company.to_owned(),
                exchange: Some("NASDAQ".to_owned()),
            }))
        };
        match ticker {
            "AAPL" => listed("Apple Inc."),
            "MSFT" => listed("Microsoft Corporation"),
            "BRK-B" | "BRK.B" => listed("Berkshire Hathaway Inc."),
            "DOWN" => Err(ProviderError::refused(DataSource::Yahoo, "no answer")),
            _ => Ok(None),
        }
    }

    fn tracked() -> WatchlistPrefs {
        WatchlistPrefs {
            enabled: true,
            source: DataSource::Yahoo,
        }
    }

    /// A provider with no key saved: Alpaca says so, and Yahoo, which needs none, answers.
    fn alpaca_without_a_key(source: DataSource, ticker: &str) -> Lookup {
        if source == DataSource::Alpaca {
            return Err(ProviderError::new(
                DataSource::Alpaca,
                degenview_market::error::ErrorKind::MissingKey,
            ));
        }
        fake_lookup(source, ticker)
    }

    /// Whether the Alpaca key of `alpaca_key_once_saved` is saved: one test turns it on.
    static ALPACA_HAS_KEY: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    fn alpaca_key_once_saved(source: DataSource, ticker: &str) -> Lookup {
        if source == DataSource::Alpaca
            && !ALPACA_HAS_KEY.load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(ProviderError::new(
                DataSource::Alpaca,
                degenview_market::error::ErrorKind::MissingKey,
            ));
        }
        fake_lookup(source, ticker)
    }

    /// Runs the sync until the watchlist is there, on the job the first pass starts.
    fn sync_until_generated(host: &mut IbkrHost, watchlists: &mut WatchlistStore) {
        work_queue::wait_until("the positions watchlist", || {
            host.sync_watchlist(watchlists);
            watchlists.lists().iter().any(|list| list.generated)
        });
    }

    fn generated_rows(watchlists: &WatchlistStore) -> Vec<(DataSource, String)> {
        watchlists
            .lists()
            .iter()
            .find(|list| list.generated)
            .map(|list| {
                list.instruments()
                    .map(|item| (item.instrument.source, item.instrument.symbol.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The account's stock positions become a list named for IBKR, with the ticker the provider
    /// lists, the company the provider names, and only what it actually lists.
    #[test]
    fn the_positions_become_a_watchlist_when_asked_for() {
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host =
            IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(fake_lookup);
        host.plant_statement(ParsedPositions {
            positions: vec![
                stock("AAPL", "NASDAQ", "Apple Inc"),
                stock("BRK B", "NYSE", "Berkshire Hathaway"),
                // No market this app has, or none the provider lists.
                stock("SAP", "IBIS", "SAP SE"),
                stock("ZZZZ", "NASDAQ", "Nobody"),
            ],
            // An option adds its stock once (AAPL is held too), and the contract after the shares.
            long_options: vec![option("AAPL")],
            // TSLA is no ticker the provider lists, so neither its stock nor its contract joins;
            // SPX has no stock here at all, so its contract is no chart the app can draw.
            options: vec![sold("MSFT"), sold("TSLA"), sold("SPX")],
            ..ParsedPositions::default()
        });
        host.set_watchlist(tracked());
        sync_until_generated(&mut host, &mut watchlists);
        let list = watchlists
            .lists()
            .iter()
            .find(|list| list.generated)
            .expect("the generated list");
        assert_eq!(list.name, "IBKR Positions");
        assert_eq!(
            generated_rows(&watchlists),
            [
                (DataSource::Yahoo, "AAPL".to_owned()),
                (DataSource::Yahoo, "BRK-B".to_owned()),
                (DataSource::Yahoo, "MSFT".to_owned()),
                (DataSource::Yahoo, "AAPL260116C00200000".to_owned()),
                (DataSource::Yahoo, "MSFT260116C00200000".to_owned()),
            ],
            "shares and their underlyings first, then the contracts the app can chart"
        );
        let names: Vec<&str> = list.instruments().map(|item| item.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Apple Inc.",
                "Berkshire Hathaway Inc.",
                "Microsoft Corporation",
                "AAPL Jan 16 2026 200 Call",
                "MSFT Jan 16 2026 200 Call",
            ]
        );
        assert_eq!(host.snapshot().watchlist_problem, None);
    }

    /// The provider is the person's choice, and a share class is written the way that provider
    /// does. Turning the feature off takes the list away.
    #[test]
    fn the_provider_sets_the_ticker_and_turning_it_off_removes_the_list() {
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host =
            IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(fake_lookup);
        host.plant_statement(ParsedPositions {
            positions: vec![stock("BRK B", "NYSE", "Berkshire Hathaway")],
            ..ParsedPositions::default()
        });
        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Alpaca,
        });
        sync_until_generated(&mut host, &mut watchlists);
        assert_eq!(
            generated_rows(&watchlists),
            [(DataSource::Alpaca, "BRK.B".to_owned())]
        );

        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Ibkr,
        });
        work_queue::wait_until("the list back on IBKR", || {
            host.sync_watchlist(&mut watchlists);
            generated_rows(&watchlists) == [(DataSource::Ibkr, "BRK.B".to_owned())]
        });

        host.set_watchlist(WatchlistPrefs {
            enabled: false,
            source: DataSource::Alpaca,
        });
        host.sync_watchlist(&mut watchlists);
        assert!(watchlists.lists().iter().all(|list| !list.generated));
    }

    /// Alpaca chosen with no key saved keeps the list on Yahoo Finance, which needs none, and the
    /// settings card says so; the rows are Yahoo's, since that is where they are read.
    #[test]
    fn a_missing_alpaca_key_keeps_the_list_on_yahoo() {
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host = IbkrHost::new(store.clone(), saved_tokens(), no_rates())
            .with_lookup(alpaca_without_a_key);
        host.plant_statement(ParsedPositions {
            positions: vec![stock("AAPL", "NASDAQ", "Apple Inc")],
            ..ParsedPositions::default()
        });
        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Alpaca,
        });
        sync_until_generated(&mut host, &mut watchlists);
        assert!(host.snapshot().watchlist_fallback);
        assert_eq!(host.snapshot().watchlist_problem, None);
        assert_eq!(
            generated_rows(&watchlists),
            [(DataSource::Yahoo, "AAPL".to_owned())]
        );
        // Choosing again starts the check over: with Alpaca's key still missing it falls back
        // again, rather than staying on a provider the person can no longer pick back into.
        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Yahoo,
        });
        assert!(!host.snapshot().watchlist_fallback);
    }

    /// A key saved after the fallback is used by the next statement read: the list moves back to
    /// Alpaca without the person picking it again.
    #[test]
    fn a_key_saved_after_the_fallback_moves_the_list_back() {
        ALPACA_HAS_KEY.store(false, std::sync::atomic::Ordering::Relaxed);
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host = IbkrHost::new(store.clone(), saved_tokens(), no_rates())
            .with_lookup(alpaca_key_once_saved);
        let statement = |host: &mut IbkrHost| {
            host.plant_statement(ParsedPositions {
                positions: vec![stock("AAPL", "NASDAQ", "Apple Inc")],
                ..ParsedPositions::default()
            })
        };
        statement(&mut host);
        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Alpaca,
        });
        sync_until_generated(&mut host, &mut watchlists);
        assert!(host.snapshot().watchlist_fallback);
        assert_eq!(
            generated_rows(&watchlists),
            [(DataSource::Yahoo, "AAPL".to_owned())]
        );

        // The key is saved; a statement read asks the chosen provider again.
        ALPACA_HAS_KEY.store(true, std::sync::atomic::Ordering::Relaxed);
        statement(&mut host);
        work_queue::wait_until("the list back on Alpaca", || {
            host.sync_watchlist(&mut watchlists);
            generated_rows(&watchlists) == [(DataSource::Alpaca, "AAPL".to_owned())]
        });
        assert!(!host.snapshot().watchlist_fallback);
        ALPACA_HAS_KEY.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// A provider that cannot answer is not a ticker it does not list: the list is not made from
    /// half the positions, and the settings card says why.
    #[test]
    fn a_provider_that_cannot_answer_keeps_the_rows_and_says_why() {
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host =
            IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(fake_lookup);
        host.plant_statement(ParsedPositions {
            positions: vec![
                stock("AAPL", "NASDAQ", "Apple Inc"),
                stock("DOWN", "NASDAQ", "Nowhere"),
            ],
            ..ParsedPositions::default()
        });
        host.set_watchlist(tracked());
        work_queue::wait_until("the failed lookup", || {
            host.sync_watchlist(&mut watchlists);
            host.snapshot().watchlist_problem.is_some()
        });
        assert!(watchlists.lists().iter().all(|list| !list.generated));
    }

    /// The choice is local, and survives a restart like the query id does: the list follows the
    /// statement again without asking.
    #[test]
    fn the_watchlist_choice_survives_a_restart() {
        let store = store();
        {
            let mut host =
                IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(fake_lookup);
            host.set_watchlist(WatchlistPrefs {
                enabled: true,
                source: DataSource::Alpaca,
            });
        }
        let host = IbkrHost::new(store, saved_tokens(), no_rates());
        assert_eq!(
            host.snapshot().watchlist,
            WatchlistPrefs {
                enabled: true,
                source: DataSource::Alpaca,
            }
        );
    }
    /// Interactive Brokers is the provider chosen first, and its option contracts are kept on it
    /// like its shares.
    #[test]
    fn ibkr_is_the_default_provider_and_contracts_stay_on_it() {
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host =
            IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(fake_lookup);
        host.plant_statement(ParsedPositions {
            positions: vec![stock("AAPL", "NASDAQ", "Apple Inc")],
            long_options: vec![option("AAPL")],
            ..ParsedPositions::default()
        });
        let prefs = WatchlistPrefs {
            enabled: true,
            ..WatchlistPrefs::default()
        };
        assert_eq!(prefs.source, DataSource::Ibkr);
        host.set_watchlist(prefs);
        sync_until_generated(&mut host, &mut watchlists);
        assert_eq!(
            generated_rows(&watchlists),
            [
                (DataSource::Ibkr, "AAPL".to_owned()),
                (DataSource::Ibkr, "AAPL260116C00200000".to_owned()),
            ]
        );
        assert_eq!(host.snapshot().watchlist_problem, None);
    }

    /// IBKR chosen but not running keeps the list on Yahoo Finance, which needs no program, and
    /// says so in the card.
    #[test]
    fn an_unreachable_ibkr_keeps_the_list_on_yahoo() {
        fn ibkr_down(source: DataSource, ticker: &str) -> Lookup {
            if source == DataSource::Ibkr {
                return Err(ProviderError::new(
                    DataSource::Ibkr,
                    degenview_market::error::ErrorKind::NotListening,
                ));
            }
            fake_lookup(source, ticker)
        }
        let store = store();
        let mut watchlists = WatchlistStore::new(store.clone());
        let mut host =
            IbkrHost::new(store.clone(), saved_tokens(), no_rates()).with_lookup(ibkr_down);
        host.plant_statement(ParsedPositions {
            positions: vec![stock("AAPL", "NASDAQ", "Apple Inc")],
            ..ParsedPositions::default()
        });
        host.set_watchlist(WatchlistPrefs {
            enabled: true,
            source: DataSource::Ibkr,
        });
        sync_until_generated(&mut host, &mut watchlists);
        assert!(host.snapshot().watchlist_fallback);
        assert_eq!(host.snapshot().watchlist_problem, None);
        assert_eq!(
            generated_rows(&watchlists),
            [(DataSource::Yahoo, "AAPL".to_owned())]
        );
    }
}
