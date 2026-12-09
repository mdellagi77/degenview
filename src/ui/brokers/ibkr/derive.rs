//! What the cockpit reads out of the statement before it draws anything: the shares grouped by their
//! underlying, the option legs — sold and long — with their strike, expiry, last price, moneyness,
//! intrinsic value and what covers them, and the closed trades the fills show.
//!
//! Pure: no egui, no network and no clock of its own — the moment is handed in — so every rule the
//! page states can be checked on its own. The page draws what is here and nothing else; a figure
//! this module leaves as `None` is a figure no source carries, never a zero. A market price leads
//! from the app's live quote, then the option chain's own last trade or underlying price, and only
//! then the statement's mark — the last resort, which the card marks stale.

use crate::i18n::{tr, tr_n};
use degenview_broker_core::option::greeks::{self, Greeks};
use degenview_broker_core::option::{Contract, parse_occ};
use degenview_broker_core::{
    Nav, OptionRight, ParsedPositions, Position, SoldOption, closed_options, market_key,
};
use degenview_market_core::market::session;
use std::collections::HashMap;

/// Where one market figure came from, cheapest first: the app's live quote, the option chain's
/// last trade or underlying price, the statement's own mark.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PriceSource {
    Live,
    Chain,
    Statement,
}

/// The prices the page hands its cards: live quotes by [`market_key`], and the chain's last price
/// and underlying price by the same key.
#[derive(Clone, Debug, Default)]
pub struct MarketPrices {
    /// Stock and underlying quotes from the app's feed.
    pub tickers: HashMap<String, f64>,
    /// Option contract quotes from the app's feed.
    pub contracts: HashMap<String, f64>,
    /// Each option chain's underlying price.
    pub chain_tickers: HashMap<String, f64>,
    /// Each option chain's last trade for a contract.
    pub chain_contracts: HashMap<String, f64>,
}

/// The milliseconds in a day: how an expiry's day and a statement's age are counted.
pub const DAY_MS: i64 = 86_400_000;

/// The shares a contract stands for.
pub const SHARES_PER_CONTRACT: f64 = 100.0;

/// The risk-free rate the option model assumes: the statement carries none, and the app has no
/// interest-rate feed. A flat rate is enough for the card's figures, which are an estimate.
const RISK_FREE_RATE: f64 = 0.04;

/// The dividend yield the option model assumes: the statement carries none, so a contract on a
/// share that pays is priced as one that does not.
const DIVIDEND_YIELD: f64 = 0.0;

/// The share of a sold option's premium whose capture closes it: `0.80` is 80%.
const CLOSE_CAPTURED: f64 = 0.80;
/// The share of the premium whose early capture closes a sold option: `0.50` is 50%.
const EARLY_CLOSE_CAPTURED: f64 = 0.50;
/// The share of a trade's sale-to-expiry life that counts as early: the first quarter.
const EARLY_CLOSE_WINDOW: f64 = 0.25;
/// The absolute delta over which a sold option is rolled.
const ROLL_DELTA: f64 = 0.42;
/// The days left below which a sold option at that delta is rolled.
const ROLL_DAYS: i64 = 21;

/// What the playbook suggests for one sold option.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice {
    /// Take the premium left: the share captured, and the share of the trade's life that had
    /// passed when the early rule fired (present only for the 50%-early rule).
    Close { captured: f64, early: Option<f64> },
    /// Roll the contract: its absolute delta and the days it has left.
    Roll { delta: f64, days: i64 },
}

/// What a comparison against the account's cash needs: the statement's cash and currency, and the
/// app's rate from that currency to dollars when the statement itself carries no rate for an option.
#[derive(Clone, Copy, Debug, Default)]
pub struct CashContext<'a> {
    pub nav: Option<&'a Nav>,
    /// Dollars per unit of the account's currency, from the app's own rate service.
    pub usd_per_base: Option<f64>,
}

impl<'a> CashContext<'a> {
    pub fn new(nav: Option<&'a Nav>, usd_per_base: Option<f64>) -> Self {
        Self { nav, usd_per_base }
    }
}

/// The day a moment falls on, counted from 1 January 1970.
pub fn day_of(ms: i64) -> i64 {
    ms.div_euclid(DAY_MS)
}

/// The calendar days from `now_ms` to `then_ms`: positive when `then_ms` is still to come.
pub fn days_between(now_ms: i64, then_ms: i64) -> i64 {
    day_of(then_ms) - day_of(now_ms)
}

/// The expiry's day, counted from 1 January 1970.
pub fn expiry_day(option: &SoldOption) -> i64 {
    day_of(option.expiry_ms)
}

/// How many days an option still has, counted by its calendar day: `0` on its own day, negative
/// once the day has passed.
pub fn days_to_expiry(option: &SoldOption, now_ms: i64) -> i64 {
    days_between(now_ms, option.expiry_ms)
}

/// Where the shares stood at the statement's last price, against the strike.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moneyness {
    InTheMoney,
    /// Within 2% of the strike, either side, in the money or out of it.
    Near,
    OutOfTheMoney,
}

/// How many of a sold call's contracts the shares the account holds cover, or whether a sold put's
/// assignment is covered by the account's cash.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverage {
    /// Calls covered by the shares held, of the contracts sold.
    Shares { covered: f64, contracts: f64 },
    /// A call no share covers.
    Uncovered,
    /// A put whose assignment the statement's cash covers.
    CashSecured,
    /// A put whose assignment the statement's cash does not cover, by how much.
    CashShort { shortfall: f64 },
    /// A put whose cover the statement cannot show: no cash figure, or another currency.
    CashUnknown,
}

impl Coverage {
    /// Whether every contract of the leg is covered: what a card's badge reads.
    pub fn is_full(self) -> bool {
        match self {
            Self::Shares { covered, contracts } => covered + 1e-9 >= contracts,
            Self::CashSecured => true,
            Self::Uncovered | Self::CashShort { .. } | Self::CashUnknown => false,
        }
    }

    /// Whether the statement says the cash does not reach the assignment.
    pub fn is_short(self) -> bool {
        matches!(self, Self::CashShort { .. })
    }
}

/// One underlying's shares: what the account holds of one ticker, added up over its lots.
#[derive(Clone, Debug, PartialEq)]
pub struct ShareCard {
    /// The market key the shares are held under ([`market_key`]).
    pub key: String,
    /// The ticker as the statement writes it.
    pub ticker: String,
    pub description: String,
    pub stocks: Vec<Position>,
    /// The app's latest quote for the ticker, when it has one.
    pub quote: Option<f64>,
    /// An option chain's price for the ticker, when it has one.
    pub chain_quote: Option<f64>,
}

impl ShareCard {
    /// The shares held, positive for a long and negative for a short.
    pub fn shares(&self) -> f64 {
        self.stocks.iter().map(|position| position.quantity).sum()
    }

    /// The currency the shares are held in, when they agree on one.
    pub fn currency(&self) -> Option<&str> {
        let mut currencies = self
            .stocks
            .iter()
            .map(|position| position.currency.as_str());
        let first = currencies.next()?;
        currencies
            .all(|currency| currency == first)
            .then_some(first)
    }

    /// What the shares are worth at the latest price the page has, when every one of them has a
    /// value.
    pub fn value(&self) -> Option<f64> {
        Some(self.last_price()? * self.shares())
    }

    /// What the shares were worth at the statement's own last prices.
    fn statement_value(&self) -> Option<f64> {
        self.currency()?;
        self.stocks
            .iter()
            .map(position_value)
            .collect::<Option<Vec<f64>>>()
            .map(|values| values.into_iter().sum())
    }

    /// What the shares weighed in the account, when they are in the account's currency: a weight is
    /// only written when it needs no conversion.
    pub fn weight(&self, nav: Option<&Nav>) -> Option<f64> {
        let nav = nav?;
        if nav.total == 0.0 || self.currency()? != nav.currency {
            return None;
        }
        Some(self.value()? / nav.total)
    }

    /// Whether the group is a quarter of the account or more.
    pub fn is_heavy(&self, nav: Option<&Nav>) -> bool {
        self.weight(nav).is_some_and(|weight| weight >= 0.25)
    }

    /// Whether the page has any last price for the group: live, or the statement's own.
    pub fn has_last_price(&self) -> bool {
        self.last_price().is_some()
    }

    /// Where the group's last price came from: the app's quote, or the statement's mark.
    pub fn price_source(&self) -> Option<PriceSource> {
        if self.quote.is_some() {
            Some(PriceSource::Live)
        } else if self.chain_quote.is_some() {
            Some(PriceSource::Chain)
        } else {
            self.statement_last_price().map(|_| PriceSource::Statement)
        }
    }

    /// What the shares cost, all of them together: the quantity times the average cost.
    pub fn cost_money(&self) -> Option<f64> {
        self.currency()?;
        Some(
            self.stocks
                .iter()
                .map(|position| position.cost_basis_price * position.quantity)
                .sum(),
        )
    }

    /// The average price the shares cost, fees included.
    pub fn cost_basis(&self) -> Option<f64> {
        let quantity = self.shares();
        if quantity.abs() < 1e-9 {
            return None;
        }
        Some(self.cost_money()? / quantity)
    }

    /// The latest price the page has for the shares: the app's quote, the option chain's price,
    /// else the statement's own.
    pub fn last_price(&self) -> Option<f64> {
        self.quote
            .or(self.chain_quote)
            .or_else(|| self.statement_last_price())
    }

    /// The last price the statement puts on the shares: the group's value over its shares.
    fn statement_last_price(&self) -> Option<f64> {
        let quantity = self.shares();
        if quantity.abs() < 1e-9 {
            return None;
        }
        Some(self.statement_value()? / quantity)
    }

    /// The gain or loss at the latest price, when every share has one.
    pub fn unrealized(&self) -> Option<f64> {
        Some(self.value()? - self.cost_money()?)
    }

    /// That gain or loss as a share of what the shares cost, when the cost is not zero.
    pub fn unrealized_percent(&self) -> Option<f64> {
        let cost = self.cost_money()?.abs();
        if cost < 1e-9 {
            return None;
        }
        Some(self.unrealized()? / cost * 100.0)
    }
}

/// What an option card's dials span for the greeks that have no bound of their own: the value each
/// takes at the contract's own strike, which is where it is largest. Delta needs no span: it runs
/// from −1 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialSpan {
    /// The contract's peak gamma, per share.
    pub gamma: f64,
    /// The contract's peak theta, per share and calendar day.
    pub theta: f64,
    /// The contract's peak vega, per share and point of volatility.
    pub vega: f64,
}

/// One option leg the account holds: a contract it sold, or one it holds long.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionLeg {
    /// The underlying's market key ([`market_key`]), which is also its chart's.
    pub key: String,
    /// The underlying's ticker as the statement writes it.
    pub underlying: String,
    pub contract: Contract,
    /// The option's latest price, a share of the contract: the app's quote, the chain's last trade,
    /// or the statement's mark.
    pub last_price: Option<f64>,
    /// Where [`last_price`](Self::last_price) came from.
    pub last_price_source: Option<PriceSource>,
    /// The premium the account sold it at, or what the long contract cost it: a share of the
    /// contract.
    pub basis: f64,
    /// The contracts held, unsigned.
    pub contracts: f64,
    pub currency: String,
    /// The sold option this leg is, or `None` for one held long.
    pub sold: Option<SoldOption>,
    /// The long position this leg is, or `None` for one sold.
    pub long: Option<Position>,
    /// Where the underlying stands: the app's latest quote, the option chain's underlying price, or
    /// the statement's last price for it.
    pub underlying_price: Option<f64>,
    /// Where [`underlying_price`](Self::underlying_price) came from.
    pub underlying_source: Option<PriceSource>,
    pub moneyness: Option<Moneyness>,
    /// How far in the money the contract is, in its currency: only for an ITM option the app's
    /// quote — or, where the feed has none, the statement — has an underlying price for.
    pub intrinsic: Option<f64>,
    /// How many days the contract still has.
    pub days: i64,
    /// What covers a sold option: shares for a call, cash for a put.
    pub coverage: Option<Coverage>,
    /// The cash taking a sold put's assignment would need, in the option's currency.
    pub assignment: Option<f64>,
    /// The same need in the account's currency, when the statement or the app's rate could convert
    /// it: what the cash bar compares with [`Nav::cash`].
    pub assignment_base: Option<f64>,
    /// What the leg has gained or lost at the option's last price.
    pub pnl: Option<f64>,
    /// The contract's delta, gamma, theta and vega, per share and signed by the side held: `None`
    /// without an implied volatility for the contract, an underlying price, or a live expiry.
    pub greeks: Option<Greeks>,
    /// What the card's dials span for gamma, theta and vega: `None` wherever the greeks are, since
    /// the model that reads one reads the other.
    pub span: Option<DialSpan>,
    /// What the playbook suggests for this sold leg, from its chain price, greeks and time left:
    /// `None` for a bought leg, and for a sold one no rule reaches.
    pub advice: Option<Advice>,
}

impl OptionLeg {
    /// Whether the account sold the contract: the other way round is one it holds long.
    pub fn is_sold(&self) -> bool {
        self.sold.is_some()
    }

    /// The instant the contract expires.
    pub fn expiry_ms(&self) -> i64 {
        match &self.sold {
            Some(option) => option.expiry_ms,
            None => session::local_instant(self.contract.expiry_day, session::OPEN_MS),
        }
    }

    /// The day the contract expires, counted from 1 January 1970.
    pub fn expiry_day(&self) -> i64 {
        self.contract.expiry_day
    }

    /// Whether the contract expires within the week, which is the first thing the page raises.
    pub fn expires_within_week(&self) -> bool {
        (0..=7).contains(&self.days)
    }

    /// How long the contract has left, as the expiry label reads it.
    pub fn expiry_label(&self) -> String {
        if self.days < 0 {
            return tr!("Expired").to_owned();
        }
        if self.days == 0 {
            return tr!("Expires today").to_owned();
        }
        tr_n!(
            self.days,
            "Expires in {count} day",
            "Expires in {count} days"
        )
    }

    /// How far through its life the contract is, as the share of the time since it was sold: `Some`
    /// from a sold leg that carries its sale date, and `None` for one held long or one whose
    /// statement has no sale date. A card draws its ring only from the fraction it gets.
    pub fn expiry_progress(&self, now_ms: i64) -> Option<f64> {
        let option = self.sold.as_ref()?;
        sale_progress(option.sold_at_ms, option.expiry_ms, now_ms)
    }
}

/// The share of one trade's sale-to-expiry life that had passed at `now_ms`, kept to 0…1:
/// `None` without a sale date, or for one that does not precede the expiry.
fn sale_progress(sold_at_ms: Option<i64>, expiry_ms: i64, now_ms: i64) -> Option<f64> {
    let sold = sold_at_ms.filter(|sold| *sold < expiry_ms)?;
    let total = (expiry_ms - sold) as f64;
    Some(((now_ms - sold) as f64 / total).clamp(0.0, 1.0))
}

/// A fraction at the precision the page writes it: three decimals, the tenth of a percent.
fn rounded_fraction(fraction: f64) -> f64 {
    (fraction * 1000.0).round() / 1000.0
}

/// The share of a sold option's premium captured at `price`: `0.8` at a fifth of the premium.
fn captured_fraction(option: &SoldOption, price: f64) -> Option<f64> {
    (option.premium > 0.0 && price.is_finite() && price > 0.0)
        .then(|| (option.premium - price) / option.premium)
}

/// What the playbook suggests for one sold option, from its chain's last price, its greeks and the
/// time left. A close wins over a roll when both reach: neither figure is taken from a price the
/// statement carries alone.
fn option_advice(
    option: &SoldOption,
    days: i64,
    greeks: Option<Greeks>,
    price: Option<f64>,
    now_ms: i64,
) -> Option<Advice> {
    if days <= 0 {
        return None;
    }
    let captured = price
        .and_then(|price| captured_fraction(option, price))
        .map(rounded_fraction);
    if let Some(captured) = captured.filter(|captured| *captured >= EARLY_CLOSE_CAPTURED) {
        if let Some(elapsed) = sale_progress(option.sold_at_ms, option.expiry_ms, now_ms) {
            let elapsed = rounded_fraction(elapsed);
            if elapsed <= EARLY_CLOSE_WINDOW {
                return Some(Advice::Close {
                    captured,
                    early: Some(elapsed),
                });
            }
        }
    }
    if let Some(captured) = captured.filter(|captured| *captured >= CLOSE_CAPTURED) {
        return Some(Advice::Close {
            captured,
            early: None,
        });
    }
    let delta = greeks.map(|greeks| rounded_fraction(greeks.delta.abs()))?;
    (delta > ROLL_DELTA && days < ROLL_DAYS).then_some(Advice::Roll { delta, days })
}

/// The statement's last price for each market it holds, by [`market_key`]: every price the statement
/// carries. A stock's row keys its ticker; an option's keys the whole contract symbol. Live quotes
/// and chain prices are not here: they are the [`MarketPrices`] of [`option_legs`], and they lead.
pub fn marks(report: &ParsedPositions) -> std::collections::HashMap<String, f64> {
    report
        .positions
        .iter()
        .chain(report.long_options.iter())
        .filter_map(|position| {
            position
                .mark_price
                .map(|mark| (market_key(&position.symbol), mark))
        })
        .collect()
}

/// The shares the account holds of `key`, positive only: what covers a call.
pub fn shares_of(report: &ParsedPositions, key: &str) -> f64 {
    report
        .positions
        .iter()
        .filter(|position| position.category.is_stock() && market_key(&position.symbol) == key)
        .map(|position| position.quantity.max(0.0))
        .sum()
}

/// The options the account still holds short, soonest expiry first.
pub fn open_sold(report: &ParsedPositions) -> Vec<&SoldOption> {
    let mut open: Vec<&SoldOption> = report
        .options
        .iter()
        .filter(|option| !option.is_closed())
        .collect();
    open.sort_by_key(|option| option.expiry_ms);
    open
}

/// The shares the account holds, one card per underlying, added up over their lots. Options are
/// not here: they are legs of their own ([`option_legs`]), never mixed into a share card.
pub fn share_cards(
    report: &ParsedPositions,
    tickers: &HashMap<String, f64>,
    chain_tickers: &HashMap<String, f64>,
) -> Vec<ShareCard> {
    let mut cards: Vec<ShareCard> = Vec::new();
    for position in &report.positions {
        if !position.category.is_stock() {
            continue;
        }
        let key = market_key(&position.symbol);
        let index = place_share(&mut cards, &key, &position.symbol);
        cards[index].stocks.push(position.clone());
    }
    for card in &mut cards {
        card.quote = tickers.get(&card.key).copied();
        card.chain_quote = chain_tickers.get(&card.key).copied();
        if card.description.trim().is_empty()
            && let Some(description) = card
                .stocks
                .iter()
                .map(|position| position.description.trim())
                .find(|description| !description.is_empty())
        {
            card.description = description.to_owned();
        }
    }
    cards.sort_by(|a, b| a.ticker.to_uppercase().cmp(&b.ticker.to_uppercase()));
    cards
}

/// The card `key` belongs to, adding it when the statement has not named it yet.
fn place_share(cards: &mut Vec<ShareCard>, key: &str, ticker: &str) -> usize {
    if let Some(index) = cards.iter().position(|card| card.key == key) {
        return index;
    }
    cards.push(ShareCard {
        key: key.to_owned(),
        ticker: ticker.trim().to_owned(),
        description: String::new(),
        stocks: Vec::new(),
        quote: None,
        chain_quote: None,
    });
    cards.len() - 1
}

/// Every option leg the account holds: the contracts it sold and the ones it holds long. `now_ms`
/// decides how long each has left. `implied_vols` holds each contract's implied volatility from its
/// chain, by [`market_key`]. `market` holds the live quotes, the chain's last prices and underlying
/// prices: a live price leads, the chain follows, and the statement's own mark is the last resort.
/// One leg is one card, so nothing here mixes a contract with the shares under it.
pub fn option_legs(
    report: &ParsedPositions,
    cash: CashContext,
    now_ms: i64,
    implied_vols: &HashMap<String, f64>,
    market: &MarketPrices,
) -> Vec<OptionLeg> {
    let marks = marks(report);
    let mut legs: Vec<OptionLeg> = open_sold(report)
        .into_iter()
        .map(|option| sold_leg(option, report, cash, &marks, implied_vols, market, now_ms))
        .collect();
    let long_positions = report.long_options.iter().chain(
        report
            .positions
            .iter()
            .filter(|position| position.category.is_option() && position.quantity > 0.0),
    );
    for position in long_positions {
        let Some(contract) = parse_occ(&position.symbol) else {
            continue;
        };
        if legs.iter().any(|leg| {
            leg.long
                .as_ref()
                .is_some_and(|held| same_position(held, position))
        }) {
            continue;
        }
        legs.push(long_leg(
            position,
            contract,
            &marks,
            implied_vols,
            market,
            now_ms,
        ));
    }
    legs
}

/// The price moneyness reads for an underlying: the app's latest quote, then the option chain's
/// underlying price, then the statement's own mark.
fn underlying_mark(
    statement: &HashMap<String, f64>,
    market: &MarketPrices,
    key: &str,
) -> (Option<f64>, Option<PriceSource>) {
    if let Some(price) = market.tickers.get(key) {
        return (Some(*price), Some(PriceSource::Live));
    }
    if let Some(price) = market.chain_tickers.get(key) {
        return (Some(*price), Some(PriceSource::Chain));
    }
    match statement.get(key).copied() {
        Some(price) => (Some(price), Some(PriceSource::Statement)),
        None => (None, None),
    }
}

/// The price of one option contract: the app's quote, then the chain's last trade, then the
/// statement's mark.
fn option_price(
    symbol: &str,
    statement: Option<f64>,
    market: &MarketPrices,
) -> (Option<f64>, Option<PriceSource>) {
    let key = market_key(symbol);
    if let Some(price) = market.contracts.get(&key) {
        return (Some(*price), Some(PriceSource::Live));
    }
    if let Some(price) = market.chain_contracts.get(&key) {
        return (Some(*price), Some(PriceSource::Chain));
    }
    match statement {
        Some(price) => (Some(price), Some(PriceSource::Statement)),
        None => (None, None),
    }
}

/// One sold option read against the app's live marks, the statement's own marks as the fallback,
/// and its cash.
fn sold_leg(
    option: &SoldOption,
    report: &ParsedPositions,
    cash: CashContext,
    marks: &HashMap<String, f64>,
    implied_vols: &HashMap<String, f64>,
    market: &MarketPrices,
    now_ms: i64,
) -> OptionLeg {
    let key = option.market();
    let (underlying_price, underlying_source) = underlying_mark(marks, market, &key);
    let shares = shares_of(report, &key);
    let (last_price, last_price_source) =
        option_price(&option.symbol, sold_last_price(report, option), market);
    let pnl =
        last_price.map(|last| (option.premium - last) * option.contracts * SHARES_PER_CONTRACT);
    let assignment = (option.right == OptionRight::Put)
        .then(|| assignment_cash(option.strike, option.contracts));
    let base = assignment.and_then(|need| assignment_base(option, need, cash));
    let days = days_to_expiry(option, now_ms);
    let greeks = signed_by_side(
        leg_greeks(
            option.right,
            option.strike,
            underlying_price,
            days,
            &option.symbol,
            implied_vols,
        ),
        true,
    );
    let advice = option_advice(option, days, greeks, last_price, now_ms);
    let span = dial_span(
        option.right,
        option.strike,
        days,
        &option.symbol,
        implied_vols,
    );
    OptionLeg {
        key,
        underlying: option.underlying.clone(),
        contract: Contract {
            underlying: option.underlying.clone(),
            expiry_day: expiry_day(option),
            right: option.right,
            strike: option.strike,
        },
        last_price,
        last_price_source,
        basis: option.premium,
        contracts: option.contracts,
        currency: option.currency.clone(),
        sold: Some(option.clone()),
        long: None,
        underlying_price,
        underlying_source,
        moneyness: moneyness(option, underlying_price),
        intrinsic: intrinsic(
            option.right,
            option.strike,
            option.contracts,
            underlying_price,
        ),
        days,
        coverage: Some(coverage(option, shares, cash)),
        assignment,
        assignment_base: base.map(|(amount, _)| amount),
        pnl,
        greeks,
        span,
        advice,
    }
}

/// One option position held long, read from its symbol.
fn long_leg(
    position: &Position,
    contract: Contract,
    marks: &HashMap<String, f64>,
    implied_vols: &HashMap<String, f64>,
    market: &MarketPrices,
    now_ms: i64,
) -> OptionLeg {
    let key = market_key(&contract.underlying);
    let (underlying_price, underlying_source) = underlying_mark(marks, market, &key);
    let expiry_ms = session::local_instant(contract.expiry_day, session::OPEN_MS);
    let (last_price, last_price_source) =
        option_price(&position.symbol, position.mark_price, market);
    let pnl = last_price
        .map(|last| (last - position.cost_basis_price) * position.quantity * SHARES_PER_CONTRACT);
    let days = days_between(now_ms, expiry_ms);
    let greeks = signed_by_side(
        leg_greeks(
            contract.right,
            contract.strike,
            underlying_price,
            days,
            &position.symbol,
            implied_vols,
        ),
        false,
    );
    let span = dial_span(
        contract.right,
        contract.strike,
        days,
        &position.symbol,
        implied_vols,
    );
    OptionLeg {
        key,
        underlying: contract.underlying.clone(),
        last_price,
        last_price_source,
        basis: position.cost_basis_price,
        contracts: position.quantity,
        currency: position.currency.clone(),
        underlying_price,
        underlying_source,
        moneyness: moneyness_of(contract.right, contract.strike, underlying_price),
        intrinsic: intrinsic(
            contract.right,
            contract.strike,
            position.quantity,
            underlying_price,
        ),
        days,
        coverage: None,
        assignment: None,
        assignment_base: None,
        contract,
        sold: None,
        long: Some(position.clone()),
        pnl,
        greeks,
        span,
        advice: None,
    }
}

/// One contract's greeks from its chain's implied volatility. `None` for a contract without a
/// volatility, an underlying price or a live expiry: the page writes a dash rather than guessing.
fn leg_greeks(
    right: OptionRight,
    strike: f64,
    underlying_price: Option<f64>,
    days: i64,
    symbol: &str,
    implied_vols: &std::collections::HashMap<String, f64>,
) -> Option<Greeks> {
    if days < 1 {
        return None;
    }
    let spot = underlying_price?;
    let volatility = *implied_vols.get(&market_key(symbol))?;
    let years = days as f64 / 365.0;
    greeks::american(
        right,
        spot,
        strike,
        years,
        RISK_FREE_RATE,
        DIVIDEND_YIELD,
        volatility,
    )
}

/// The peak gamma, theta and vega of a contract: what its card's dials span. Each is largest at the
/// strike, so the model is asked for the contract priced there. `None` without a volatility or a
/// live expiry, as for [`leg_greeks`].
fn dial_span(
    right: OptionRight,
    strike: f64,
    days: i64,
    symbol: &str,
    implied_vols: &HashMap<String, f64>,
) -> Option<DialSpan> {
    if days < 1 {
        return None;
    }
    let volatility = *implied_vols.get(&market_key(symbol))?;
    let peak = greeks::american(
        right,
        strike,
        strike,
        days as f64 / 365.0,
        RISK_FREE_RATE,
        DIVIDEND_YIELD,
        volatility,
    )?;
    Some(DialSpan {
        gamma: peak.gamma.abs(),
        theta: peak.theta.abs(),
        vega: peak.vega.abs(),
    })
}

/// A contract's greeks as the position holds them: a sold contract's are the other way round.
fn signed_by_side(greeks: Option<Greeks>, sold: bool) -> Option<Greeks> {
    let greeks = greeks?;
    let sign = if sold { -1.0 } else { 1.0 };
    Some(Greeks {
        delta: greeks.delta * sign,
        gamma: greeks.gamma * sign,
        theta: greeks.theta * sign,
        vega: greeks.vega * sign,
    })
}

/// The statement's last price for a sold option: the mark of the option position row that carries
/// the same contract, or the mark kept with the sold option itself. `None` when the statement has
/// neither, which the page writes as a dash rather than guessing.
pub fn sold_last_price(report: &ParsedPositions, option: &SoldOption) -> Option<f64> {
    report
        .positions
        .iter()
        .chain(report.long_options.iter())
        .find(|position| same_contract(option, position))
        .and_then(|position| position.mark_price)
        .or(option.mark_price)
}

/// Whether a sold option and a position are the same contract, by IBKR's id when both carry it and
/// by the symbol otherwise.
fn same_contract(option: &SoldOption, position: &Position) -> bool {
    if position.category.is_option() && position.quantity < 0.0 {
        return match (option.conid, position.conid) {
            (Some(option), Some(position)) => option == position,
            _ => market_key(&option.symbol) == market_key(&position.symbol),
        };
    }
    false
}

/// Whether two position rows are the same contract: the same holding the statement may have listed
/// once in the typed rows and once beside the long options.
fn same_position(a: &Position, b: &Position) -> bool {
    match (a.conid, b.conid) {
        (Some(a), Some(b)) => a == b,
        _ => market_key(&a.symbol) == market_key(&b.symbol),
    }
}

/// The cash taking a contract's assignment would need: a hundred shares of the strike per contract.
pub fn assignment_cash(strike: f64, contracts: f64) -> f64 {
    strike * contracts * SHARES_PER_CONTRACT
}

/// A sold put's assignment in the account's currency, and whether it was converted to get there. The
/// statement's own `fxRateToBase` is used when the row carries one; otherwise only a USD option in a
/// non-USD account can be converted, through the app's rate. `None` is a conversion the statement
/// and the app together cannot make, never a guessed one.
pub fn assignment_base(option: &SoldOption, need: f64, cash: CashContext) -> Option<(f64, bool)> {
    let nav = cash.nav?;
    let currency = option.currency.trim();
    if currency.is_empty() || currency.eq_ignore_ascii_case(&nav.currency) {
        return Some((need, false));
    }
    if let Some(rate) = option.fx_rate_to_base.filter(|rate| *rate > 0.0) {
        return Some((need * rate, true));
    }
    if currency.eq_ignore_ascii_case("USD")
        && !nav.currency.eq_ignore_ascii_case("USD")
        && let Some(usd_per_base) = cash.usd_per_base.filter(|rate| *rate > 0.0)
    {
        return Some((need / usd_per_base, true));
    }
    None
}

/// How much of a sold option is covered: shares for a call, the statement's cash for a put. A put's
/// assignment the statement cannot price — no cash figure, or a currency it cannot convert — is
/// unknown, never assumed covered.
pub fn coverage(option: &SoldOption, shares: f64, cash: CashContext) -> Coverage {
    match option.right {
        OptionRight::Call => {
            let covered = (shares.max(0.0) / SHARES_PER_CONTRACT).min(option.contracts);
            if covered <= 1e-9 {
                Coverage::Uncovered
            } else {
                Coverage::Shares {
                    covered,
                    contracts: option.contracts,
                }
            }
        }
        OptionRight::Put => {
            let needed = assignment_cash(option.strike, option.contracts);
            let Some((needed, _)) = assignment_base(option, needed, cash) else {
                return Coverage::CashUnknown;
            };
            let Some(nav) = cash.nav else {
                return Coverage::CashUnknown;
            };
            match nav.cash {
                Some(cash) if cash + 1e-9 >= needed => Coverage::CashSecured,
                Some(cash) => Coverage::CashShort {
                    shortfall: needed - cash,
                },
                None => Coverage::CashUnknown,
            }
        }
    }
}

/// Where the shares stood at the underlying price the page has — the app's latest quote, or the
/// statement's last price where the feed has none — against the strike. `None` without a price: the
/// page never claims an option is in the money on a price it does not have.
pub fn moneyness(option: &SoldOption, mark: Option<f64>) -> Option<Moneyness> {
    moneyness_of(option.right, option.strike, mark)
}

/// [`moneyness`] for a contract's parts, which a long option has without a [`SoldOption`]. The band
/// around the strike is measured both ways: a contract within 2% of it is [`Moneyness::Near`] on
/// either side, in the money or not, and only one further out is in or out of the money.
pub fn moneyness_of(right: OptionRight, strike: f64, mark: Option<f64>) -> Option<Moneyness> {
    let mark = mark?;
    if strike <= 0.0 {
        return None;
    }
    let distance = (mark - strike).abs() / strike;
    if distance <= 0.02 + 1e-9 {
        return Some(Moneyness::Near);
    }
    let in_the_money = match right {
        OptionRight::Call => mark > strike,
        OptionRight::Put => mark < strike,
    };
    Some(if in_the_money {
        Moneyness::InTheMoney
    } else {
        Moneyness::OutOfTheMoney
    })
}

/// How far in the money a contract is, in its currency: the shares it stands for times the distance
/// between the underlying and the strike. `None` when it is not in the money or the page has no
/// underlying price for it.
pub fn intrinsic(
    right: OptionRight,
    strike: f64,
    contracts: f64,
    mark: Option<f64>,
) -> Option<f64> {
    let mark = mark?;
    let each = match right {
        OptionRight::Call if mark > strike => mark - strike,
        OptionRight::Put if mark < strike => strike - mark,
        _ => return None,
    };
    Some(each * contracts * SHARES_PER_CONTRACT)
}

/// What every open sold put in the account would need together, in the account's currency: the
/// assignment cash of the ones the statement or the app can convert, how many puts stand open, how
/// many have no rate, and the cash the account holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AssignmentSummary {
    /// The assignment cash of the puts that could be converted, in the account's currency.
    pub total: f64,
    /// Open sold puts, converted or not.
    pub puts: usize,
    /// Open sold puts whose option currency has no rate into the account's: their assignment is not
    /// in [`Self::total`].
    pub unconverted: usize,
    /// The cash the account's summary states, in its own currency.
    pub cash: Option<f64>,
}

/// Every open sold put added up against the account's cash: what their assignment would take, and
/// what the statement cannot convert. Calls and closed trades are not here: a call's assignment is
/// shares, not cash.
pub fn assignment_summary(report: &ParsedPositions, cash: CashContext) -> AssignmentSummary {
    let mut summary = AssignmentSummary {
        total: 0.0,
        puts: 0,
        unconverted: 0,
        cash: cash.nav.and_then(|nav| nav.cash),
    };
    for option in open_sold(report)
        .into_iter()
        .filter(|option| option.right == OptionRight::Put)
    {
        summary.puts += 1;
        let need = assignment_cash(option.strike, option.contracts);
        match assignment_base(option, need, cash) {
            Some((amount, _)) => summary.total += amount,
            None => summary.unconverted += 1,
        }
    }
    summary
}

/// How much of the available cash an assignment needs: `need / available`, kept to the bar's own
/// 0…1. An assignment larger than the cash fills the bar and is short by the difference; a need
/// against no cash at all fills it too, since nothing covers it.
pub fn assignment_fraction(need: f64, available: f64) -> f64 {
    if need <= 0.0 {
        return 0.0;
    }
    if available <= 0.0 {
        return 1.0;
    }
    (need / available).clamp(0.0, 1.0)
}

/// The tiles the account header states under its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Counts {
    pub positions: usize,
    pub short_options: usize,
    pub expiring: usize,
}

/// The statement's counts, as the header writes them: the positions it lists — shares and long
/// options — the options still sold short, and those expiring within 30 days.
pub fn counts(report: &ParsedPositions, now_ms: i64) -> Counts {
    let open = open_sold(report);
    Counts {
        positions: report.positions.len() + report.long_options.len(),
        short_options: open.len(),
        expiring: open
            .iter()
            .filter(|option| (0..=30).contains(&days_to_expiry(option, now_ms)))
            .count(),
    }
}

/// The closed options the fills show, newest close first: the trades the positions section no
/// longer holds.
pub fn closed(report: &ParsedPositions) -> Vec<SoldOption> {
    let report_day = report
        .nav
        .as_ref()
        .and_then(|nav| nav.report_date)
        .or_else(|| {
            report
                .positions
                .iter()
                .find_map(|position| position.report_date)
        })
        .map(day_of);
    let (mut closed, _) = closed_options(&report.option_fills, &report.options, report_day);
    closed.sort_by_key(|option| std::cmp::Reverse(option.ends_at()));
    closed
}

/// What the shares are worth: the statement's own value, or its last price over the quantity when
/// the section leaves the value out.
fn position_value(position: &Position) -> Option<f64> {
    position
        .position_value
        .or_else(|| position.mark_price.map(|mark| mark * position.quantity))
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::AssetCategory;
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;

    /// A moment `days` calendar days after the test's epoch day (1 January 2027).
    fn at(days: i64) -> i64 {
        session::local_instant(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
    }

    fn stock(symbol: &str, quantity: f64, cost: f64, mark: Option<f64>) -> Position {
        Position {
            account: "U1234567".to_owned(),
            conid: None,
            symbol: symbol.to_owned(),
            description: format!("{symbol} Inc"),
            category: AssetCategory::Stock,
            listing_exchange: "NASDAQ".to_owned(),
            currency: "USD".to_owned(),
            fx_rate_to_base: None,
            quantity,
            cost_basis_price: cost,
            cost_basis_money: Some(cost * quantity),
            mark_price: mark,
            position_value: mark.map(|mark| mark * quantity),
            report_date: None,
        }
    }

    fn long_option(symbol: &str, quantity: f64, cost: f64, mark: Option<f64>) -> Position {
        let mut position = stock(symbol, quantity, cost, mark);
        position.category = AssetCategory::Other("OPT".to_owned());
        position
    }

    fn option(
        underlying: &str,
        right: OptionRight,
        strike: f64,
        contracts: f64,
        premium: f64,
        expiry_days: i64,
        mark: Option<f64>,
    ) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!(
                "{underlying:<6}270115{}{:08.0}",
                right.letter(),
                strike * 1000.0
            ),
            conid: None,
            right,
            strike,
            expiry_ms: at(expiry_days),
            contracts,
            premium,
            currency: "USD".to_owned(),
            fx_rate_to_base: None,
            mark_price: mark,
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn nav(total: f64, cash: Option<f64>) -> Nav {
        Nav {
            account: "U1234567".to_owned(),
            currency: "USD".to_owned(),
            total,
            cash,
            stocks: None,
            options: None,
            bonds: None,
            report_date: None,
        }
    }

    /// Two share holdings and two contracts sold against them.
    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.47)),
                stock("SOFI", 100.0, 9.0, Some(15.28)),
            ],
            options: vec![
                option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20, Some(4.1)),
                option("SOFI", OptionRight::Call, 15.0, 1.0, 2.0, 10, Some(1.2)),
            ],
            ..ParsedPositions::default()
        }
    }

    /// The shares are one card each and the options are legs of their own: a card never mixes the
    /// two, whatever underlying they share.
    #[test]
    fn shares_and_options_are_read_apart() {
        let report = report();
        let shares = share_cards(
            &report,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        );
        assert_eq!(shares.len(), 2, "{shares:#?}");
        assert!(shares.iter().all(|card| card.stocks.len() == 1));
        assert!(shares.iter().all(|card| card.ticker != "OPT"));
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs.len(), 2, "{legs:#?}");
        assert!(legs.iter().all(OptionLeg::is_sold));
        assert_eq!(legs[0].underlying, "SOFI", "soonest expiry first");
        assert_eq!(legs[1].underlying, "NU");
    }

    /// A long option position is a leg of its own, read from its symbol, beside the ones sold.
    #[test]
    fn a_long_option_is_a_leg_beside_the_ones_sold() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.47))],
            long_options: vec![long_option("NU    270115C00015000", 2.0, 3.0, Some(4.5))],
            options: vec![option("NU", OptionRight::Call, 18.0, 1.0, 6.5, 20, None)],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs.len(), 2, "{legs:#?}");
        assert!(legs.iter().any(|leg| !leg.is_sold()));
        let long = legs
            .iter()
            .find(|leg| !leg.is_sold())
            .expect("the long leg");
        assert_eq!(long.contract.strike, 15.0);
        assert_eq!(long.contracts, 2.0);
        assert_eq!(long.last_price, Some(4.5));
        assert_eq!(long.pnl, Some((4.5 - 3.0) * 2.0 * 100.0));
    }

    /// The expiry ring follows the sale when the statement has one: the sold leg with a sale date
    /// gives the elapsed share at its midpoint, while one held long or one whose statement carries
    /// no sale date has no fraction to draw.
    #[test]
    fn the_expiry_progress_follows_the_sale() {
        let mut sold = option("NU", OptionRight::Call, 18.0, 1.0, 1.0, 30, None);
        sold.sold_at_ms = Some(at(0));
        let report = ParsedPositions {
            options: vec![sold],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(15),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert!((legs[0].expiry_progress(at(15)).expect("a sale date") - 0.5).abs() < 1e-9);
        assert_eq!(legs[0].expiry_label(), "Expires in 15 days");

        let undated = ParsedPositions {
            options: vec![option("NU", OptionRight::Call, 18.0, 1.0, 1.0, 30, None)],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &undated,
            CashContext::default(),
            at(15),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].expiry_progress(at(15)), None);

        let long = ParsedPositions {
            long_options: vec![long_option("NU    270115C00015000", 1.0, 3.0, Some(4.0))],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &long,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].expiry_progress(at(0)), None);
        assert_eq!(legs[0].expiry_progress(at(30)), None);
    }

    /// A sold option's last price is the mark of the position row it came from, or the mark kept
    /// with the option; a contract neither carries has none.
    #[test]
    fn a_sold_option_takes_its_last_price_from_its_position_row() {
        let mut sold = option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20, Some(4.0));
        let mut row = long_option("NU    270115C00018000", -3.0, 6.5, Some(4.25));
        row.currency = "USD".to_owned();
        let report = ParsedPositions {
            positions: vec![row],
            options: vec![sold.clone()],
            ..ParsedPositions::default()
        };
        assert_eq!(sold_last_price(&report, &sold), Some(4.25));
        sold.mark_price = None;
        let report = ParsedPositions {
            options: vec![sold.clone()],
            ..ParsedPositions::default()
        };
        assert_eq!(sold_last_price(&report, &sold), None);
    }

    #[test]
    fn an_option_in_the_money_takes_its_intrinsic_value_from_the_underlying() {
        let call = option("NU", OptionRight::Call, 15.0, 3.0, 1.0, 20, None);
        let amount = intrinsic(call.right, call.strike, 3.0, Some(15.42)).expect("an amount");
        assert!((amount - 126.0).abs() < 1e-9, "{amount}");
        let put = option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20, None);
        assert_eq!(
            intrinsic(put.right, put.strike, 2.0, Some(17.25)),
            Some(150.0)
        );
        // Out of the money has no intrinsic amount, and no price none either.
        assert_eq!(intrinsic(call.right, call.strike, 3.0, Some(14.0)), None);
        assert_eq!(intrinsic(call.right, call.strike, 3.0, None), None);
    }

    #[test]
    fn a_call_is_covered_by_the_shares_held_for_it() {
        let call = option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20, None);
        assert_eq!(
            coverage(&call, 300.0, CashContext::default()),
            Coverage::Shares {
                covered: 3.0,
                contracts: 3.0
            }
        );
        assert_eq!(
            coverage(&call, 250.0, CashContext::default()),
            Coverage::Shares {
                covered: 2.5,
                contracts: 3.0
            }
        );
        assert_eq!(
            coverage(&call, 0.0, CashContext::default()),
            Coverage::Uncovered
        );
        // Only long shares cover a call: a short of them covers nothing.
        assert_eq!(
            coverage(&call, -300.0, CashContext::default()),
            Coverage::Uncovered
        );
    }

    #[test]
    fn a_put_is_cash_secured_only_when_the_statement_says_so() {
        let put = option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20, None);
        assert_eq!(
            coverage(
                &put,
                0.0,
                CashContext::new(Some(&nav(10_000.0, Some(3_600.0))), None)
            ),
            Coverage::CashSecured
        );
        assert_eq!(
            coverage(
                &put,
                0.0,
                CashContext::new(Some(&nav(10_000.0, Some(3_000.0))), None)
            ),
            Coverage::CashShort { shortfall: 600.0 }
        );
        assert_eq!(
            coverage(
                &put,
                0.0,
                CashContext::new(Some(&nav(10_000.0, None)), None)
            ),
            Coverage::CashUnknown
        );
        let mut euros = nav(10_000.0, Some(10_000.0));
        euros.currency = "EUR".to_owned();
        assert_eq!(
            coverage(&put, 0.0, CashContext::new(Some(&euros), None)),
            Coverage::CashUnknown
        );
    }

    /// The account's cash is in its own currency: a USD option in a EUR account is converted with
    /// the statement's `fxRateToBase` before it is compared with the cash.
    #[test]
    fn a_put_is_covered_when_the_statement_converts_its_currency() {
        let mut put = option("NU", OptionRight::Put, 20.0, 5.0, 1.0, 20, None);
        put.currency = "USD".to_owned();
        put.fx_rate_to_base = Some(0.9);
        let mut account = nav(100_000.0, Some(8_000.0));
        account.currency = "EUR".to_owned();
        let cash = CashContext::new(Some(&account), None);
        let need = assignment_cash(put.strike, put.contracts);
        assert_eq!(assignment_base(&put, need, cash), Some((9_000.0, true)));
        assert_eq!(
            coverage(&put, 0.0, cash),
            Coverage::CashShort { shortfall: 1_000.0 }
        );
        account.cash = Some(9_000.0);
        let cash = CashContext::new(Some(&account), None);
        assert_eq!(coverage(&put, 0.0, cash), Coverage::CashSecured);
    }

    /// A USD option in a EUR account without a statement rate falls back to the app's own rate: the
    /// need in dollars over dollars per euro.
    #[test]
    fn a_put_falls_back_to_the_apps_rate_for_a_usd_option() {
        let mut put = option("NU", OptionRight::Put, 20.0, 5.0, 1.0, 20, None);
        put.currency = "USD".to_owned();
        let mut account = nav(100_000.0, Some(8_000.0));
        account.currency = "EUR".to_owned();
        let cash = CashContext::new(Some(&account), Some(1.25));
        // $10,000 / 1.25 USD per EUR = €8,000, exactly the cash.
        assert_eq!(assignment_base(&put, 10_000.0, cash), Some((8_000.0, true)));
        assert_eq!(coverage(&put, 0.0, cash), Coverage::CashSecured);
    }

    /// A put in the account's own currency, or one whose currency the statement leaves empty, needs
    /// no conversion. Anything else the statement cannot convert stays unknown.
    #[test]
    fn a_put_with_no_usable_rate_stays_unknown() {
        let mut same = option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20, None);
        same.currency = "EUR".to_owned();
        let mut account = nav(100_000.0, Some(3_600.0));
        account.currency = "EUR".to_owned();
        assert_eq!(
            assignment_base(&same, 3_600.0, CashContext::new(Some(&account), None)),
            Some((3_600.0, false))
        );

        same.currency.clear();
        assert_eq!(
            assignment_base(&same, 3_600.0, CashContext::new(Some(&account), None)),
            Some((3_600.0, false))
        );

        let mut sterling = option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20, None);
        sterling.currency = "GBP".to_owned();
        assert_eq!(
            coverage(&sterling, 0.0, CashContext::new(Some(&account), None)),
            Coverage::CashUnknown
        );
    }

    #[test]
    fn the_moneyness_reads_the_statement_last_price_against_the_strike() {
        let call = option("NU", OptionRight::Call, 15.0, 1.0, 1.0, 20, None);
        assert_eq!(moneyness(&call, Some(15.2)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(14.9)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(15.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(14.0)), Some(Moneyness::OutOfTheMoney));
        assert_eq!(moneyness(&call, Some(16.0)), Some(Moneyness::InTheMoney));
        assert_eq!(moneyness(&call, None), None);

        let put = option("NU", OptionRight::Put, 18.0, 1.0, 1.0, 20, None);
        assert_eq!(moneyness(&put, Some(17.5)), Some(Moneyness::InTheMoney));
        assert_eq!(moneyness(&put, Some(17.8)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(18.2)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(20.0)), Some(Moneyness::OutOfTheMoney));
    }

    /// The 2% band sits on both sides of the strike, and its edge is exact: a strike of 100 is near
    /// from 98.00 to 102.00, in the money just outside it on the call's side and out on the other.
    #[test]
    fn the_band_around_the_strike_is_the_same_either_side() {
        let call = option("NU", OptionRight::Call, 100.0, 1.0, 1.0, 30, None);
        assert_eq!(moneyness(&call, Some(102.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(101.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(100.01)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(99.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(98.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(102.01)), Some(Moneyness::InTheMoney));
        assert_eq!(
            moneyness(&call, Some(97.99)),
            Some(Moneyness::OutOfTheMoney)
        );

        let put = option("NU", OptionRight::Put, 100.0, 1.0, 1.0, 30, None);
        assert_eq!(moneyness(&put, Some(99.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(98.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(97.99)), Some(Moneyness::InTheMoney));
        assert_eq!(moneyness(&put, Some(101.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(102.0)), Some(Moneyness::Near));
        assert_eq!(
            moneyness(&put, Some(102.01)),
            Some(Moneyness::OutOfTheMoney)
        );
    }

    /// The account header's counts: the positions the statement lists, the options still short, and
    /// the ones expiring in the next 30 days.
    #[test]
    fn the_counts_are_what_the_statement_still_holds() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.0))],
            long_options: vec![long_option("NU    270115C00010000", 1.0, 2.0, Some(3.0))],
            options: vec![
                option("NU", OptionRight::Call, 18.0, 1.0, 1.0, 5, None),
                option("SOFI", OptionRight::Call, 15.0, 1.0, 1.0, 30, None),
                option("GRAB", OptionRight::Call, 5.0, 1.0, 1.0, 60, None),
            ],
            ..ParsedPositions::default()
        };
        let counts = counts(&report, at(0));
        assert_eq!(counts.positions, 2);
        assert_eq!(counts.short_options, 3);
        assert_eq!(counts.expiring, 2);
    }

    /// Two lots of one ticker add up: the quantity, the cost and the gain at the last price.
    #[test]
    fn a_group_adds_up_its_lots() {
        let report = ParsedPositions {
            positions: vec![
                stock("NU", 100.0, 10.0, Some(12.0)),
                stock("NU", 200.0, 13.0, Some(12.0)),
            ],
            ..ParsedPositions::default()
        };
        let card = &share_cards(
            &report,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )[0];
        assert_eq!(card.shares(), 300.0);
        assert_eq!(card.cost_basis(), Some(12.0));
        assert_eq!(card.last_price(), Some(12.0));
        assert_eq!(card.value(), Some(3_600.0));
        assert_eq!(card.unrealized(), Some(0.0));
        assert_eq!(card.unrealized_percent(), Some(0.0));
    }

    /// A group a quarter of the account is heavy, and one in another currency has no weight to
    /// measure.
    #[test]
    fn a_group_is_heavy_only_when_it_has_a_weight() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.0))],
            ..ParsedPositions::default()
        };
        let card = &share_cards(
            &report,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )[0];
        assert!(card.is_heavy(Some(&nav(1_000.0, None))));
        let mut euros = nav(1_000.0, None);
        euros.currency = "EUR".to_owned();
        assert!(!card.is_heavy(Some(&euros)));
    }

    /// A holding whose statement row has no last price says so rather than inventing one.
    #[test]
    fn a_holding_without_a_last_price_is_named() {
        let report = ParsedPositions {
            positions: vec![stock("PATH", 250.0, 18.4, None)],
            ..ParsedPositions::default()
        };
        let card = &share_cards(
            &report,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        )[0];
        assert!(!card.has_last_price());
        assert_eq!(card.unrealized(), None);
    }

    /// A contract takes its greeks from its chain's implied volatility, per share and on the side
    /// the account holds: a sold call's delta is negative and its theta positive, a bought call's
    /// the other way round.
    #[test]
    fn a_contract_with_its_chain_volatility_has_greeks_on_its_side() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![option(
                "NU",
                OptionRight::Call,
                18.0,
                3.0,
                6.5,
                20,
                Some(4.1),
            )],
            long_options: vec![long_option("NU    270115C00015000", 1.0, 3.0, Some(4.0))],
            ..ParsedPositions::default()
        };
        let vols = std::collections::HashMap::from([
            ("NU270115C00018000".to_owned(), 0.42),
            ("NU270115C00015000".to_owned(), 0.35),
        ]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &vols,
            &MarketPrices::default(),
        );
        let sold = legs
            .iter()
            .find(|leg| leg.is_sold())
            .expect("the sold call");
        let greeks = sold.greeks.expect("the sold call's greeks");
        assert!(
            greeks.delta < 0.0 && greeks.gamma < 0.0 && greeks.theta > 0.0 && greeks.vega < 0.0,
            "a sold call: {greeks:#?}"
        );
        assert!(
            greeks.delta.abs() < 1.0,
            "per contract, not three contracts' delta: {greeks:#?}"
        );
        let bought = legs
            .iter()
            .find(|leg| !leg.is_sold())
            .expect("the bought call");
        let greeks = bought.greeks.expect("the bought call's greeks");
        assert!(
            greeks.delta > 0.0 && greeks.gamma > 0.0 && greeks.theta < 0.0 && greeks.vega > 0.0,
            "a bought call: {greeks:#?}"
        );
    }

    /// A live quote leads the chain's last trade, which leads the statement's mark; the same holds
    /// for the underlying, and the source travels with the figure.
    #[test]
    fn a_live_price_leads_the_chain_and_then_the_statement() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![option(
                "NU",
                OptionRight::Call,
                18.0,
                1.0,
                5.0,
                20,
                Some(4.0),
            )],
            ..ParsedPositions::default()
        };
        let key = "NU270115C00018000";
        let contracts = std::collections::HashMap::from([(key.to_owned(), 1.0)]);
        let chain_contracts = std::collections::HashMap::from([(key.to_owned(), 2.0)]);
        let tickers = std::collections::HashMap::from([("NU".to_owned(), 20.0)]);
        let chain_tickers = std::collections::HashMap::from([("NU".to_owned(), 18.0)]);
        let market = MarketPrices {
            tickers: tickers.clone(),
            contracts,
            chain_tickers: chain_tickers.clone(),
            chain_contracts,
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market,
        );
        assert_eq!(legs[0].last_price, Some(1.0));
        assert_eq!(legs[0].last_price_source, Some(PriceSource::Live));
        assert_eq!(legs[0].underlying_price, Some(20.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Live));
        assert_eq!(
            legs[0].advice,
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );

        let chain = MarketPrices {
            tickers: std::collections::HashMap::new(),
            contracts: std::collections::HashMap::new(),
            chain_tickers: chain_tickers.clone(),
            chain_contracts: std::collections::HashMap::from([(key.to_owned(), 2.0)]),
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &chain,
        );
        assert_eq!(legs[0].last_price, Some(2.0));
        assert_eq!(legs[0].last_price_source, Some(PriceSource::Chain));
        assert_eq!(legs[0].underlying_price, Some(18.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Chain));

        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].last_price, Some(4.0));
        assert_eq!(legs[0].last_price_source, Some(PriceSource::Statement));
        assert_eq!(legs[0].underlying_price, Some(14.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Statement));
    }

    /// A stock's live quote leads its statement mark and carries the value and P&L with it.
    #[test]
    fn a_live_stock_quote_leads_the_statement_mark() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.47))],
            ..ParsedPositions::default()
        };
        let live = share_cards(
            &report,
            &std::collections::HashMap::from([("NU".to_owned(), 20.0)]),
            &std::collections::HashMap::new(),
        );
        assert_eq!(live[0].last_price(), Some(20.0));
        assert_eq!(live[0].value(), Some(6_000.0));
        assert_eq!(live[0].unrealized(), Some(2_400.0));
        assert_eq!(live[0].price_source(), Some(PriceSource::Live));

        let stated = share_cards(
            &report,
            &std::collections::HashMap::new(),
            &std::collections::HashMap::new(),
        );
        assert_eq!(stated[0].last_price(), Some(13.47));
        assert_eq!(stated[0].price_source(), Some(PriceSource::Statement));
    }

    /// A contract whose chain has no implied volatility, or whose expiry has passed, has no
    /// greeks: the page writes a dash rather than a guess.
    #[test]
    fn a_contract_without_a_volatility_or_a_live_expiry_has_no_greeks() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![option(
                "NU",
                OptionRight::Call,
                18.0,
                1.0,
                6.5,
                20,
                Some(4.1),
            )],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].greeks, None);

        let vols = std::collections::HashMap::from([("NU270115C00018000".to_owned(), 0.42)]);
        let expired = option_legs(
            &report,
            CashContext::default(),
            at(30),
            &vols,
            &MarketPrices::default(),
        );
        assert_eq!(expired[0].days, -10);
        assert_eq!(expired[0].greeks, None);
    }

    fn sold_for_advice(premium: f64, sold_at: Option<i64>, expiry_ms: i64) -> SoldOption {
        SoldOption {
            underlying: "NU".into(),
            symbol: "NU    270115C00018000".into(),
            conid: None,
            right: OptionRight::Call,
            strike: 18.0,
            expiry_ms,
            contracts: 1.0,
            premium,
            currency: "USD".into(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: sold_at,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn held_greeks(delta: f64) -> Option<Greeks> {
        Some(Greeks {
            delta,
            gamma: 0.0,
            theta: 0.0,
            vega: 0.0,
        })
    }

    /// A market with live ticker prices.
    fn market(tickers: &std::collections::HashMap<String, f64>) -> MarketPrices {
        MarketPrices {
            tickers: tickers.clone(),
            ..MarketPrices::default()
        }
    }

    /// A market whose option prices come from the chain.
    fn chain_prices(contracts: &std::collections::HashMap<String, f64>) -> MarketPrices {
        MarketPrices {
            chain_contracts: contracts.clone(),
            ..MarketPrices::default()
        }
    }

    /// A sold option whose chain price has fallen to a fifth of its premium has captured 80% and
    /// closes; a tenth of a percent less does not.
    #[test]
    fn eighty_percent_of_the_premium_closes_the_leg() {
        let option = sold_for_advice(5.0, None, at(40));
        assert_eq!(
            option_advice(&option, 40, None, Some(1.0), at(10)),
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );
        assert_eq!(option_advice(&option, 40, None, Some(1.005), at(10)), None);
    }

    /// The same 50% captured in the first quarter of the trade closes; captured later, it does
    /// not, and a full 80% still does.
    #[test]
    fn fifty_percent_early_closes_while_later_it_does_not() {
        let option = sold_for_advice(5.0, Some(at(0)), at(40));
        assert_eq!(
            option_advice(&option, 40, None, Some(2.5), at(5)),
            Some(Advice::Close {
                captured: 0.5,
                early: Some(0.125)
            })
        );
        assert_eq!(option_advice(&option, 40, None, Some(2.5), at(20)), None);
        assert_eq!(
            option_advice(&option, 40, None, Some(1.0), at(20)),
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );
    }

    /// A delta over 0.42 with fewer than 21 days left rolls; exactly 0.42, or exactly 20 days but
    /// a lower delta, does not.
    #[test]
    fn a_high_delta_near_expiry_rolls() {
        let option = sold_for_advice(5.0, None, at(40));
        assert_eq!(
            option_advice(&option, 20, held_greeks(0.5), Some(5.0), at(10)),
            Some(Advice::Roll {
                delta: 0.5,
                days: 20
            })
        );
        assert_eq!(
            option_advice(&option, 20, held_greeks(0.42), Some(5.0), at(10)),
            None
        );
        assert_eq!(
            option_advice(&option, 21, held_greeks(0.5), Some(5.0), at(10)),
            None
        );
        // A low delta at 20 days does not roll either.
        assert_eq!(
            option_advice(&option, 20, held_greeks(0.3), Some(1.0), at(10)),
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );
    }

    /// A close wins over a roll when both reach, and a leg with no chain price has no captured
    /// premium to close; its delta can still roll it.
    #[test]
    fn a_close_wins_over_a_roll_and_a_leg_without_a_price_only_rolls() {
        let option = sold_for_advice(5.0, None, at(40));
        assert_eq!(
            option_advice(&option, 20, held_greeks(0.5), Some(1.0), at(10)),
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );
        assert_eq!(
            option_advice(&option, 20, held_greeks(0.5), None, at(10)),
            Some(Advice::Roll {
                delta: 0.5,
                days: 20
            })
        );
        assert_eq!(
            option_advice(&option, 0, held_greeks(0.5), Some(1.0), at(10)),
            None,
            "an expired contract has no advice"
        );
    }

    /// The cards' sold leg carries the advice its chain price gives; a bought leg has none.
    #[test]
    fn a_sold_leg_carries_the_advice_and_a_bought_one_does_not() {
        let report = ParsedPositions {
            options: vec![option("NU", OptionRight::Call, 18.0, 1.0, 5.0, 20, None)],
            long_options: vec![long_option("NU    270115C00015000", 1.0, 3.0, Some(4.0))],
            ..ParsedPositions::default()
        };
        let prices = std::collections::HashMap::from([("NU270115C00018000".to_owned(), 1.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &chain_prices(&prices),
        );
        let sold = legs
            .iter()
            .find(|leg| leg.is_sold())
            .expect("the sold call");
        assert_eq!(
            sold.advice,
            Some(Advice::Close {
                captured: 0.8,
                early: None
            })
        );
        let bought = legs
            .iter()
            .find(|leg| !leg.is_sold())
            .expect("the bought call");
        assert_eq!(bought.advice, None);
    }

    /// The closed options are the trades the positions no longer hold, newest close first.
    #[test]
    fn closed_options_are_read_from_the_fills() {
        let mut report = report();
        let symbol = "NU    270115C00018000".to_owned();
        report.option_fills = vec![
            degenview_broker_core::Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: symbol.clone(),
                category: AssetCategory::Other("OPT".to_owned()),
                currency: "USD".to_owned(),
                side: degenview_broker_core::TradeSide::Sell,
                quantity: 1.0,
                price: 4.0,
                at_ms: at(-10),
            },
            degenview_broker_core::Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol,
                category: AssetCategory::Other("OPT".to_owned()),
                currency: "USD".to_owned(),
                side: degenview_broker_core::TradeSide::Buy,
                quantity: 1.0,
                price: 1.0,
                at_ms: at(-2),
            },
        ];
        let closed = closed(&report);
        assert_eq!(closed.len(), 1, "{closed:#?}");
        assert_eq!(closed[0].profit(), Some(300.0));
    }

    /// A quote for an underlying the statement does not hold makes the card's moneyness, and says it
    /// did: ORCL at $150 against a 100 put is out of the money, with no ITM amount.
    #[test]
    fn a_live_quote_gives_moneyness_to_an_underlying_the_statement_does_not_price() {
        let put = option("ORCL", OptionRight::Put, 100.0, 2.0, 3.0, 40, None);
        let report = ParsedPositions {
            options: vec![put],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&live),
        );
        assert_eq!(legs.len(), 1, "{legs:#?}");
        let leg = &legs[0];
        assert_eq!(leg.moneyness, Some(Moneyness::OutOfTheMoney));
        assert_eq!(leg.intrinsic, None, "out of the money has no amount");
        assert_eq!(leg.underlying_price, Some(150.0));
        assert_eq!(leg.underlying_source, Some(PriceSource::Live));
        // The statement has no last price for the option itself: only moneyness reads the quote.
        assert_eq!(leg.last_price, None);
        assert_eq!(leg.pnl, None);
    }

    /// A quote for an underlying the statement does not price gives an in-the-money contract its ITM
    /// amount, from that quote.
    #[test]
    fn an_itm_amount_uses_the_live_quote() {
        let put = option("ORCL", OptionRight::Put, 200.0, 2.0, 3.0, 40, None);
        let report = ParsedPositions {
            options: vec![put],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&live),
        );
        assert_eq!(legs[0].moneyness, Some(Moneyness::InTheMoney));
        assert_eq!(legs[0].intrinsic, Some(10_000.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Live));
    }

    /// A leg in the money inside the band is marked near the strike and still states its ITM amount,
    /// which is what tells the two apart: a put 13 at 12.90 is near by 10 cents.
    #[test]
    fn a_near_the_strike_leg_keeps_its_itm_amount() {
        let put = option("NU", OptionRight::Put, 13.0, 1.0, 1.0, 20, None);
        let report = ParsedPositions {
            options: vec![put],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("NU".to_owned(), 12.9)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&live),
        );
        assert_eq!(legs[0].moneyness, Some(Moneyness::Near));
        let intrinsic = legs[0].intrinsic.expect("an ITM amount");
        assert!(
            (intrinsic - 10.0).abs() < 1e-9,
            "the ITM amount is kept: {intrinsic}"
        );
    }

    /// The app's latest quote leads the statement's own mark, and the card says the price is the
    /// quote's: ORCL at $150 against the statement's $160 is in the money by $10,000, not $8,000.
    #[test]
    fn a_live_quote_leads_the_statements_mark() {
        let put = option("ORCL", OptionRight::Put, 200.0, 2.0, 3.0, 40, None);
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 100.0, Some(160.0))],
            options: vec![put],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&live),
        );
        assert_eq!(legs[0].underlying_price, Some(150.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Live));
        assert_eq!(legs[0].intrinsic, Some(10_000.0));
    }

    /// A live mark leads the statement's own for a bought contract too, and one with no live mark
    /// falls back to the statement.
    #[test]
    fn a_live_mark_leads_for_a_bought_leg_and_the_statement_is_the_fallback() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            long_options: vec![
                long_option("NU    270115C00015000", 1.0, 3.0, Some(4.0)),
                long_option("GRAB  271217C00004500", 1.0, 2.0, Some(2.7)),
            ],
            ..ParsedPositions::default()
        };
        let live =
            std::collections::HashMap::from([("NU".to_owned(), 16.0), ("GRAB".to_owned(), 5.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&live),
        );
        let nu = legs
            .iter()
            .find(|leg| leg.underlying == "NU")
            .expect("the NU leg");
        assert_eq!(nu.underlying_price, Some(16.0));
        assert_eq!(nu.underlying_source, Some(PriceSource::Live));
        assert_eq!(nu.intrinsic, Some(100.0));

        let without = std::collections::HashMap::from([("GRAB".to_owned(), 5.0)]);
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &market(&without),
        );
        let nu = legs
            .iter()
            .find(|leg| leg.underlying == "NU")
            .expect("the NU leg");
        assert_eq!(nu.underlying_price, Some(14.0));
        assert_eq!(nu.underlying_source, Some(PriceSource::Statement));
    }

    /// A sold leg with no live mark reads the statement's own, and one with neither is unknown.
    #[test]
    fn a_sold_leg_falls_back_to_the_statement_and_then_to_nothing() {
        let put = option("ORCL", OptionRight::Put, 200.0, 2.0, 3.0, 40, None);
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 100.0, Some(160.0))],
            options: vec![put],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].underlying_price, Some(160.0));
        assert_eq!(legs[0].underlying_source, Some(PriceSource::Statement));
        assert_eq!(legs[0].intrinsic, Some(8_000.0));
    }

    /// No statement mark and no quote leaves moneyness and the ITM amount unknown, never a guess.
    #[test]
    fn without_a_price_moneyness_is_unknown() {
        let put = option("ORCL", OptionRight::Put, 200.0, 2.0, 3.0, 40, None);
        let report = ParsedPositions {
            options: vec![put],
            ..ParsedPositions::default()
        };
        let legs = option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].moneyness, None);
        assert_eq!(legs[0].intrinsic, None);
        assert_eq!(legs[0].underlying_price, None);
        assert_eq!(legs[0].underlying_source, None);
    }

    /// The assignment summary adds every open sold put up in the account's currency, counts the ones
    /// with no rate, and states the cash. Calls and closed trades are not assignments.
    #[test]
    fn the_assignment_summary_adds_the_open_sold_puts_up() {
        let mut closed = option("SOFI", OptionRight::Put, 5.0, 1.0, 1.0, 40, None);
        closed.closed_at_ms = Some(at(0));
        closed.bought_back = Some(1.0);
        let report = ParsedPositions {
            options: vec![
                option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20, None),
                option("SOFI", OptionRight::Put, 16.0, 1.0, 1.0, 20, None),
                option("NU", OptionRight::Call, 20.0, 3.0, 1.0, 20, None),
                closed,
            ],
            ..ParsedPositions::default()
        };
        let summary = assignment_summary(
            &report,
            CashContext::new(Some(&nav(9_000.0, Some(4_000.0))), None),
        );
        assert_eq!(summary.puts, 2);
        assert_eq!(summary.unconverted, 0);
        assert_eq!(summary.total, 5_200.0);
        assert_eq!(summary.cash, Some(4_000.0));
        assert!((assignment_fraction(summary.total, 4_000.0) - 1.0).abs() < 1e-9);
        assert!((assignment_fraction(2_000.0, 25_000.0) - 0.08).abs() < 1e-9);
        assert_eq!(assignment_fraction(2_000.0, 0.0), 1.0);
    }

    /// A put in another currency is counted in the account's when the statement's rate converts it,
    /// and counted as unconverted when it cannot.
    #[test]
    fn the_assignment_summary_counts_what_it_could_not_convert() {
        let mut converted = option("ORCL", OptionRight::Put, 10.0, 1.0, 1.0, 20, None);
        converted.fx_rate_to_base = Some(0.9);
        let mut unknown = option("SAP", OptionRight::Put, 20.0, 1.0, 1.0, 20, None);
        unknown.currency = "GBP".to_owned();
        let mut account = nav(9_000.0, Some(4_000.0));
        account.currency = "EUR".to_owned();
        let report = ParsedPositions {
            options: vec![converted, unknown],
            ..ParsedPositions::default()
        };
        let summary = assignment_summary(&report, CashContext::new(Some(&account), None));
        assert_eq!(summary.puts, 2);
        assert_eq!(summary.unconverted, 1);
        assert_eq!(summary.total, 900.0);
    }

    /// No open sold put is no assignment to state.
    #[test]
    fn an_account_without_sold_puts_has_no_assignment() {
        let report = ParsedPositions {
            options: vec![option("NU", OptionRight::Call, 20.0, 3.0, 1.0, 20, None)],
            ..ParsedPositions::default()
        };
        let summary = assignment_summary(
            &report,
            CashContext::new(Some(&nav(9_000.0, Some(4_000.0))), None),
        );
        assert_eq!(summary.puts, 0);
        assert_eq!(summary.total, 0.0);
        assert_eq!(summary.unconverted, 0);
    }
}
