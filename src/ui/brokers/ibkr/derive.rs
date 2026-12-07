//! What the cockpit reads out of the statement before it draws anything: the positions grouped by
//! their underlying, each group's bearings, the coverage and moneyness of the options the account
//! sold, and the short list of things that need a person's attention.
//!
//! Pure: no egui, no network and no clock of its own — the moment is handed in — so every rule the
//! page states can be checked on its own. The page draws what is here and nothing else; a figure
//! this module leaves as `None` is a figure the statement does not carry, never a zero.

use crate::i18n::{join_list, tr, tr_n};
use crate::ui::kit::time_text::date_text;
use degenview_broker_core::option::{Contract, parse_occ};
use degenview_broker_core::{
    AssetCategory, Nav, OptionRight, ParsedPositions, Position, SoldOption, closed_options,
    market_key,
};

/// The milliseconds in a day: how an expiry's day and a statement's age are counted.
pub const DAY_MS: i64 = 86_400_000;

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

/// How long an option has left, as the page writes it: `Today` on its own day, `Expired` once the
/// day has passed, and the count of days otherwise.
pub fn expiry_text(option: &SoldOption, now_ms: i64) -> String {
    if option.expiry_ms <= 0 {
        return "—".to_owned();
    }
    match days_to_expiry(option, now_ms) {
        days if days < 0 => tr!("Expired").to_owned(),
        0 => tr!("Today").to_owned(),
        days => tr_n!(days, "in {count} day", "in {count} days"),
    }
}

/// The shares a contract stands for.
pub const SHARES_PER_CONTRACT: f64 = 100.0;

/// One open option the account sold, as the cockpit reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub option: SoldOption,
    pub coverage: Coverage,
    pub moneyness: Option<Moneyness>,
    pub days: i64,
}

/// How many of a sold call's contracts the shares the account holds cover, or whether a sold put's
/// strike is covered by the account's cash.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Coverage {
    /// Calls covered by the shares held, of the contracts sold.
    Shares { covered: f64, contracts: f64 },
    /// A call no share covers.
    Uncovered,
    /// A put whose strike the statement's cash covers.
    CashSecured,
    /// A put whose cover the statement cannot show: no cash figure, another currency, or not enough.
    CashUnknown,
}

impl Coverage {
    /// Whether every contract of the leg is covered: what a card's badge reads.
    pub fn is_full(self) -> bool {
        match self {
            Self::Shares { covered, contracts } => covered + 1e-9 >= contracts,
            Self::CashSecured => true,
            Self::Uncovered | Self::CashUnknown => false,
        }
    }
}

/// Where the shares stood at the statement's mark, against the strike.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Moneyness {
    InTheMoney,
    /// Within 2% of the strike, either side, but not in the money.
    Near,
    OutOfTheMoney,
}

/// A long option position, with its contract read out of its symbol when the symbol carries one.
#[derive(Clone, Debug, PartialEq)]
pub struct LongOption {
    pub position: Position,
    pub contract: Option<Contract>,
}

/// What a card is about: an underlying's market key, or the rows no underlying names.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CardId {
    Underlying(String),
    Other,
}

/// One underlying's holdings: its shares, the options sold against it, and the options held long.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// The market key the group is held under, or `None` for the rows no underlying names.
    pub key: Option<String>,
    /// The ticker as the statement writes it, or the underlying an option names.
    pub ticker: String,
    pub description: String,
    pub stocks: Vec<Position>,
    /// The options still sold short, soonest expiry first.
    pub sold: Vec<SoldOption>,
    pub long_options: Vec<LongOption>,
    /// Rows that belong to no underlying this app can name, on the Other holdings card.
    pub others: Vec<Position>,
}

impl Card {
    pub fn is_other(&self) -> bool {
        self.key.is_none()
    }

    /// The card a detail sheet opens by: the underlying's key, or the Other holdings card.
    pub fn id(&self) -> CardId {
        match &self.key {
            Some(key) => CardId::Underlying(key.clone()),
            None => CardId::Other,
        }
    }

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

    /// What the shares are worth at the statement's marks, when every one of them has a value.
    pub fn value(&self) -> Option<f64> {
        self.currency()?;
        self.stocks
            .iter()
            .map(position_value)
            .collect::<Option<Vec<f64>>>()
            .map(|values| values.into_iter().sum())
    }

    /// What the whole group weighed in the account, when the shares are in the account's currency:
    /// a weight is only written when it needs no conversion.
    pub fn weight(&self, nav: Option<&Nav>) -> Option<f64> {
        let nav = nav?;
        if nav.total == 0.0 || self.currency()? != nav.currency {
            return None;
        }
        Some(self.value()? / nav.total)
    }

    /// What the shares cost, all of them together.
    fn cost_money(&self) -> Option<f64> {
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

    /// The mark the statement put on the shares: the group's value over its shares.
    pub fn mark(&self) -> Option<f64> {
        let quantity = self.shares();
        if quantity.abs() < 1e-9 {
            return None;
        }
        Some(self.value()? / quantity)
    }

    /// The gain or loss at the statement's mark, when every share has one.
    pub fn unrealized(&self) -> Option<f64> {
        self.currency()?;
        self.stocks
            .iter()
            .map(Position::unrealized)
            .collect::<Option<Vec<f64>>>()
            .map(|values| values.into_iter().sum())
    }

    /// That gain or loss as a share of what the shares cost, when the cost is not zero.
    pub fn unrealized_percent(&self) -> Option<f64> {
        let cost = self.cost_money()?.abs();
        if cost < 1e-9 {
            return None;
        }
        Some(self.unrealized()? / cost * 100.0)
    }

    /// The description to show beside the ticker: the shares' own, or the first contract's.
    fn description_of(&self) -> String {
        self.stocks
            .first()
            .map(|position| position.description.clone())
            .or_else(|| {
                self.long_options
                    .first()
                    .map(|long| long.position.description.clone())
            })
            .filter(|description| !description.trim().is_empty())
            .unwrap_or_default()
    }
}

/// What the shares are worth: the statement's own value, or its mark over the quantity when the
/// section leaves the value out.
fn position_value(position: &Position) -> Option<f64> {
    position
        .position_value
        .or_else(|| position.mark_price.map(|mark| mark * position.quantity))
}

/// The statement's mark for each market it holds, by [`market_key`]: the only price the page has.
pub fn marks(report: &ParsedPositions) -> std::collections::HashMap<String, f64> {
    report
        .positions
        .iter()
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

/// Groups the statement's rows by underlying: the shares under their market, the options still sold
/// against it, and the long options the statement lists. Rows that name no underlying this app can
/// read are on one Other holdings card.
pub fn cards(report: &ParsedPositions) -> Vec<Card> {
    let mut cards: Vec<Card> = Vec::new();
    // The open options sold, which the statement lists in their own section rather than among the
    // positions. A negative option position is that same row, so it is not added a second time.
    let sold = open_sold(report);

    for position in &report.positions {
        match &position.category {
            AssetCategory::Stock => {
                let key = market_key(&position.symbol);
                let index = place(&mut cards, Some(key), &position.symbol);
                cards[index].stocks.push(position.clone());
            }
            category if category.is_option() && position.quantity > 0.0 => {
                let contract = parse_occ(&position.symbol);
                let (key, ticker) = match &contract {
                    Some(contract) => (
                        Some(market_key(&contract.underlying)),
                        contract.underlying.clone(),
                    ),
                    None => (None, position.symbol.trim().to_owned()),
                };
                let index = place(&mut cards, key, &ticker);
                cards[index].long_options.push(LongOption {
                    position: position.clone(),
                    contract,
                });
            }
            category if category.is_option() => {
                // A short option the statement's own section does not list: there is no strike or
                // expiry to place it by, so it is shown with the rows no chart takes.
                let named = sold.iter().any(|option| same_contract(option, position));
                if !named {
                    let index = place(&mut cards, None, tr!("Other holdings"));
                    cards[index].others.push(position.clone());
                }
            }
            _ => {
                let index = place(&mut cards, None, tr!("Other holdings"));
                cards[index].others.push(position.clone());
            }
        }
    }

    for option in sold {
        let key = option.market();
        let index = place(&mut cards, Some(key), &option.underlying);
        // The statement's own row for the contract carries the underlying's name; the sold option
        // itself does not.
        if cards[index].description.trim().is_empty()
            && let Some(position) = report
                .positions
                .iter()
                .find(|position| same_contract(option, position))
        {
            cards[index].description = position.description.clone();
        }
        cards[index].sold.push(option.clone());
    }

    for card in &mut cards {
        card.sold.sort_by_key(|option| option.expiry_ms);
        let description = card.description_of();
        if !description.trim().is_empty() {
            card.description = description;
        }
    }
    cards.sort_by(|a, b| match (a.is_other(), b.is_other()) {
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ => a.ticker.to_uppercase().cmp(&b.ticker.to_uppercase()),
    });
    cards
}

/// The card `key` belongs to, adding it when the statement has not named it yet. `key` is `None`
/// for the Other holdings card, which is one card however many rows land on it.
fn place(cards: &mut Vec<Card>, key: Option<String>, ticker: &str) -> usize {
    if let Some(key) = &key
        && let Some(index) = cards
            .iter()
            .position(|card| card.key.as_deref() == Some(key))
    {
        return index;
    }
    if key.is_none()
        && let Some(index) = cards.iter().position(Card::is_other)
    {
        return index;
    }
    cards.push(Card {
        key,
        ticker: ticker.to_owned(),
        description: String::new(),
        stocks: Vec::new(),
        sold: Vec::new(),
        long_options: Vec::new(),
        others: Vec::new(),
    });
    cards.len() - 1
}

/// Whether an option position and a sold option are the same contract, by IBKR's id when both
/// carry it and by the symbol otherwise.
fn same_contract(option: &SoldOption, position: &Position) -> bool {
    match (option.conid, position.conid) {
        (Some(option), Some(position)) => option == position,
        _ => market_key(&option.symbol) == market_key(&position.symbol),
    }
}

/// The card `key` names, with its legs read against the statement's marks and cash.
pub fn legs(card: &Card, report: &ParsedPositions, nav: Option<&Nav>, now_ms: i64) -> Vec<Leg> {
    let marks = marks(report);
    card.sold
        .iter()
        .map(|option| leg_at(option, &marks, report, nav, now_ms))
        .collect()
}

/// One sold option read against the statement's marks and cash. `marks` is [`marks`], passed in
/// when a caller has several legs to read from one statement.
pub fn leg_at(
    option: &SoldOption,
    marks: &std::collections::HashMap<String, f64>,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    now_ms: i64,
) -> Leg {
    let key = option.market();
    let shares = shares_of(report, &key);
    Leg {
        option: option.clone(),
        coverage: coverage(option, shares, nav),
        moneyness: moneyness(option, marks.get(&key).copied()),
        days: days_to_expiry(option, now_ms),
    }
}

/// How much of an option sold is covered: shares for a call, the statement's cash for a put.
pub fn coverage(option: &SoldOption, shares: f64, nav: Option<&Nav>) -> Coverage {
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
            let needed = option.strike * option.contracts * SHARES_PER_CONTRACT;
            match nav {
                Some(nav)
                    if nav.currency == option.currency
                        && nav.cash.is_some_and(|cash| cash + 1e-9 >= needed) =>
                {
                    Coverage::CashSecured
                }
                _ => Coverage::CashUnknown,
            }
        }
    }
}

/// Where the shares stood at the statement's mark, against the strike. `None` without a mark: the
/// page never claims an option is in the money on a price it does not have.
pub fn moneyness(option: &SoldOption, mark: Option<f64>) -> Option<Moneyness> {
    let mark = mark?;
    if option.strike <= 0.0 {
        return None;
    }
    let in_the_money = match option.right {
        OptionRight::Call => mark > option.strike,
        OptionRight::Put => mark < option.strike,
    };
    if in_the_money {
        return Some(Moneyness::InTheMoney);
    }
    let distance = (mark - option.strike).abs() / option.strike;
    Some(if distance <= 0.02 {
        Moneyness::Near
    } else {
        Moneyness::OutOfTheMoney
    })
}

/// The name a card is labelled with, from what it holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Badge {
    Shares,
    CoveredCalls,
    ShortCalls,
    CashSecuredPuts,
    ShortPuts,
    LongOptions,
    Mixed,
    ShortShares,
    Other,
}

/// What a card holds, in the shortest true words: the label never advises, it only says which way
/// round the position is.
pub fn badge(card: &Card, nav: Option<&Nav>) -> Badge {
    if card.is_other() {
        return Badge::Other;
    }
    let shares = card.shares();
    let long_stock = shares > 1e-9;
    let short_stock = shares < -1e-9;
    let calls: Vec<&SoldOption> = card
        .sold
        .iter()
        .filter(|option| option.right == OptionRight::Call)
        .collect();
    let puts: Vec<&SoldOption> = card
        .sold
        .iter()
        .filter(|option| option.right == OptionRight::Put)
        .collect();
    let long_options = !card.long_options.is_empty();
    let has_options = !calls.is_empty() || !puts.is_empty() || long_options;

    if card.stocks.is_empty() && !has_options {
        return Badge::Other;
    }
    if long_options && (long_stock || short_stock || !calls.is_empty() || !puts.is_empty()) {
        return Badge::Mixed;
    }
    if long_options {
        return Badge::LongOptions;
    }
    if !calls.is_empty() && !puts.is_empty() {
        return Badge::Mixed;
    }
    if !calls.is_empty() {
        let covered = calls
            .iter()
            .all(|option| coverage(option, shares, nav).is_full());
        return if covered {
            Badge::CoveredCalls
        } else {
            Badge::ShortCalls
        };
    }
    if !puts.is_empty() {
        let secured = puts
            .iter()
            .all(|option| coverage(option, shares, nav).is_full());
        return if secured {
            Badge::CashSecuredPuts
        } else {
            Badge::ShortPuts
        };
    }
    if short_stock && !long_stock {
        Badge::ShortShares
    } else if long_stock {
        Badge::Shares
    } else {
        Badge::Other
    }
}

/// The tiles the account header states under its value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Counts {
    pub positions: usize,
    pub short_options: usize,
    pub expiring: usize,
}

/// The statement's counts, as the header writes them: the positions it lists, the options still
/// sold short, and those expiring within 30 days.
pub fn counts(report: &ParsedPositions, now_ms: i64) -> Counts {
    let open = open_sold(report);
    Counts {
        positions: report.positions.len(),
        short_options: open.len(),
        expiring: open
            .iter()
            .filter(|option| (0..=30).contains(&days_to_expiry(option, now_ms)))
            .count(),
    }
}

/// How loudly an item asks to be seen. Red is a true loss or an option in the money; everything
/// that is only about time or completeness is amber.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Severity {
    Red,
    Amber,
}

/// What an attention item's quiet action does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    ShowTables,
    Refresh,
}

/// One thing the statement says a person may want to look at.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub severity: Severity,
    /// The order within a severity: the most consequential first.
    priority: u8,
    pub headline: String,
    pub detail: String,
    pub action: Action,
}

/// The items the statement carries, at most four, worst first. An empty list is a statement with
/// nothing to raise: the page then draws no attention card at all.
pub fn attention(
    report: &ParsedPositions,
    nav: Option<&Nav>,
    read_at: Option<i64>,
    now_ms: i64,
) -> Vec<Item> {
    let open = open_sold(report);
    let marks = marks(report);
    let cards = cards(report);
    let mut items: Vec<Item> = Vec::new();

    let expiring: Vec<&SoldOption> = open
        .iter()
        .copied()
        .filter(|option| (0..=7).contains(&days_to_expiry(option, now_ms)))
        .collect();
    if !expiring.is_empty() {
        let tickers: Vec<&str> = expiring
            .iter()
            .map(|option| option.underlying.as_str())
            .collect();
        items.push(Item {
            severity: Severity::Amber,
            priority: 1,
            headline: tr_n!(
                expiring.len(),
                "{count} sold option expires within 7 days",
                "{count} sold options expire within 7 days"
            ),
            detail: tr!("Expiring: {options}", options = join_list(&tickers)),
            action: Action::ShowTables,
        });
    }

    let mut in_the_money: Vec<&SoldOption> = Vec::new();
    let mut near: Vec<&SoldOption> = Vec::new();
    for option in &open {
        match moneyness(option, marks.get(&option.market()).copied()) {
            Some(Moneyness::InTheMoney) => in_the_money.push(option),
            Some(Moneyness::Near) => near.push(option),
            _ => {}
        }
    }
    if !in_the_money.is_empty() {
        let tickers: Vec<&str> = in_the_money
            .iter()
            .map(|option| option.underlying.as_str())
            .collect();
        items.push(Item {
            severity: Severity::Red,
            priority: 0,
            headline: tr_n!(
                in_the_money.len(),
                "{count} sold option is in the money",
                "{count} sold options are in the money"
            ),
            detail: tr!(
                "At the statement's mark: {options}",
                options = join_list(&tickers)
            ),
            action: Action::ShowTables,
        });
    } else if !near.is_empty() {
        let tickers: Vec<&str> = near
            .iter()
            .map(|option| option.underlying.as_str())
            .collect();
        items.push(Item {
            severity: Severity::Amber,
            priority: 2,
            headline: tr_n!(
                near.len(),
                "{count} sold option is within 2% of its strike",
                "{count} sold options are within 2% of their strike"
            ),
            detail: tr!(
                "At the statement's mark: {options}",
                options = join_list(&tickers)
            ),
            action: Action::ShowTables,
        });
    }

    // The biggest group that is a quarter of the account or more. Only a group whose value is in
    // the account's own currency has a weight, so a mixed account never states a guessed share.
    let heaviest = cards
        .iter()
        .filter_map(|card| card.weight(nav).map(|weight| (card, weight)))
        .filter(|(_, weight)| *weight >= 0.25)
        .max_by(|(_, a), (_, b)| a.total_cmp(b));
    if let Some((card, weight)) = heaviest {
        items.push(Item {
            severity: Severity::Amber,
            priority: 3,
            headline: tr!(
                "{ticker} is {percent} of the account",
                ticker = card.ticker,
                percent = whole_percent(weight)
            ),
            detail: tr!("Measured at the statement's marks.").to_owned(),
            action: Action::ShowTables,
        });
    }

    if let Some(read_at) = read_at {
        let days = days_between(read_at, now_ms);
        if days > 7 {
            items.push(Item {
                severity: Severity::Amber,
                priority: 0,
                headline: tr_n!(
                    days,
                    "The statement is {count} day old",
                    "The statement is {count} days old"
                ),
                detail: tr!("Last read on {date}.", date = date_text(read_at)),
                action: Action::Refresh,
            });
        }
    }

    let rows = report.skipped.len() + report.unreadable;
    if rows > 0 {
        items.push(Item {
            severity: Severity::Amber,
            priority: 4,
            headline: tr_n!(
                rows,
                "{count} statement row has no chart",
                "{count} statement rows have no chart"
            ),
            detail: tr!("They are listed under Not charted.").to_owned(),
            action: Action::ShowTables,
        });
    }

    let unmarked = report
        .positions
        .iter()
        .filter(|position| position.mark_price.is_none())
        .count();
    if unmarked > 0 {
        items.push(Item {
            severity: Severity::Amber,
            priority: 5,
            headline: tr_n!(
                unmarked,
                "{count} position has no statement mark",
                "{count} positions have no statement mark"
            ),
            detail: tr_n!(unmarked, "Its P&L is left out.", "Their P&L is left out."),
            action: Action::ShowTables,
        });
    }

    items.sort_by_key(|item| (item.severity, item.priority));
    items.truncate(4);
    items
}

/// A fraction as a whole percentage: `32%`.
pub fn whole_percent(fraction: f64) -> String {
    format!("{:.0}%", (fraction * 100.0).round())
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

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::{AssetCategory, Position};
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;

    /// A moment `days` calendar days after the test's epoch day (1 January 2027).
    fn at(days: i64) -> i64 {
        session::at_local(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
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
            quantity,
            cost_basis_price: cost,
            cost_basis_money: Some(cost * quantity),
            mark_price: mark,
            position_value: mark.map(|mark| mark * quantity),
            report_date: None,
        }
    }

    fn option(
        underlying: &str,
        right: OptionRight,
        strike: f64,
        contracts: f64,
        premium: f64,
        expiry_days: i64,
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

    /// Two holdings and one contract sold against one of them, with a bond that names no market.
    fn report() -> ParsedPositions {
        let mut bond = stock("US912828XG87", 10_000.0, 98.5156, Some(98.5156));
        bond.category = AssetCategory::Other("BOND".to_owned());
        ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.47)),
                stock("SOFI", 100.0, 9.0, Some(15.28)),
                bond,
            ],
            options: vec![
                option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20),
                option("SOFI", OptionRight::Call, 15.0, 1.0, 2.0, 10),
            ],
            ..ParsedPositions::default()
        }
    }

    /// The statement's rows gather under their own ticker: the shares, the contract sold against
    /// them and the bond, which names no underlying, on the Other holdings card.
    #[test]
    fn the_rows_are_grouped_by_underlying() {
        let cards = cards(&report());
        assert_eq!(cards.len(), 3, "{cards:#?}");
        let nu = cards.iter().find(|card| card.ticker == "NU").expect("NU");
        assert_eq!(nu.stocks.len(), 1);
        assert_eq!(nu.sold.len(), 1);
        let other = cards.iter().find(|card| card.is_other()).expect("Other");
        assert_eq!(other.others.len(), 1);
        assert_eq!(other.others[0].symbol, "US912828XG87");
        // Other holdings is last, whatever its ticker would sort as.
        assert!(cards.last().is_some_and(Card::is_other));
    }

    /// A sold option is the same row as the negative option position the statement lists, so the
    /// two are not drawn as two holdings.
    /// A group with no shares still takes the underlying's name from the statement's own row for
    /// the contract.
    #[test]
    fn an_option_only_card_takes_the_description_from_its_position_row() {
        let contract = option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20);
        let mut position = stock("NU", -3.0, 0.0, None);
        position.symbol = contract.symbol.clone();
        position.category = AssetCategory::Other("OPT".to_owned());
        position.description = "Nu Holdings Ltd - Class A".to_owned();
        let report = ParsedPositions {
            positions: vec![position],
            options: vec![contract],
            ..ParsedPositions::default()
        };
        let cards = cards(&report);
        assert_eq!(cards[0].description, "Nu Holdings Ltd - Class A");
    }

    #[test]
    fn a_short_option_position_is_not_added_beside_the_contract_sold() {
        let contract = option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20);
        let mut position = stock("NU", -300.0, 0.0, None);
        position.symbol = contract.symbol.clone();
        position.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            positions: vec![position],
            options: vec![contract],
            ..ParsedPositions::default()
        };
        let cards = cards(&report);
        assert_eq!(cards.len(), 1, "{cards:#?}");
        assert_eq!(cards[0].sold.len(), 1);
        assert!(cards[0].others.is_empty());
    }

    /// A long option is filed under the underlying its symbol names; one whose symbol is not a
    /// contract is left on Other holdings rather than invented.
    #[test]
    fn long_options_follow_their_contract_and_stay_raw_without_one() {
        let mut parsed = stock("NU", 1.0, 2.0, Some(3.0));
        parsed.symbol = "NU    270115C00015000".to_owned();
        parsed.category = AssetCategory::Other("OPT".to_owned());
        let mut raw = stock("SOMETHING  ELSE", 1.0, 2.0, Some(3.0));
        raw.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            positions: vec![parsed, raw],
            ..ParsedPositions::default()
        };
        let cards = cards(&report);
        let nu = cards.iter().find(|card| card.ticker == "NU").expect("NU");
        assert_eq!(nu.long_options.len(), 1);
        assert!(nu.long_options[0].contract.is_some());
        let other = cards.iter().find(|card| card.is_other()).expect("Other");
        assert_eq!(other.long_options.len(), 1);
        assert!(other.long_options[0].contract.is_none());
    }

    #[test]
    fn a_call_is_covered_by_the_shares_held_for_it() {
        let call = option("NU", OptionRight::Call, 18.0, 3.0, 6.5, 20);
        assert_eq!(
            coverage(&call, 300.0, None),
            Coverage::Shares {
                covered: 3.0,
                contracts: 3.0
            }
        );
        assert_eq!(
            coverage(&call, 250.0, None),
            Coverage::Shares {
                covered: 2.5,
                contracts: 3.0
            }
        );
        assert_eq!(coverage(&call, 0.0, None), Coverage::Uncovered);
        // Only long shares cover a call: a short of them covers nothing.
        assert_eq!(coverage(&call, -300.0, None), Coverage::Uncovered);
        assert!(
            Coverage::Shares {
                covered: 2.5,
                contracts: 3.0
            }
            .is_full()
                == false
        );
    }

    #[test]
    fn a_put_is_cash_secured_only_when_the_statement_says_so() {
        let put = option("NU", OptionRight::Put, 18.0, 2.0, 1.0, 20);
        assert_eq!(
            coverage(&put, 0.0, Some(&nav(10_000.0, Some(3_600.0)))),
            Coverage::CashSecured
        );
        assert_eq!(
            coverage(&put, 0.0, Some(&nav(10_000.0, Some(3_599.0)))),
            Coverage::CashUnknown
        );
        assert_eq!(
            coverage(&put, 0.0, Some(&nav(10_000.0, None))),
            Coverage::CashUnknown
        );
        let mut euros = nav(10_000.0, Some(10_000.0));
        euros.currency = "EUR".to_owned();
        assert_eq!(coverage(&put, 0.0, Some(&euros)), Coverage::CashUnknown);
    }

    #[test]
    fn the_moneyness_reads_the_statement_mark_against_the_strike() {
        let call = option("NU", OptionRight::Call, 15.0, 1.0, 1.0, 20);
        assert_eq!(moneyness(&call, Some(15.2)), Some(Moneyness::InTheMoney));
        assert_eq!(moneyness(&call, Some(14.9)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(15.0)), Some(Moneyness::Near));
        assert_eq!(moneyness(&call, Some(14.0)), Some(Moneyness::OutOfTheMoney));
        assert_eq!(moneyness(&call, None), None);

        let put = option("NU", OptionRight::Put, 18.0, 1.0, 1.0, 20);
        assert_eq!(moneyness(&put, Some(17.5)), Some(Moneyness::InTheMoney));
        assert_eq!(moneyness(&put, Some(18.2)), Some(Moneyness::Near));
        assert_eq!(moneyness(&put, Some(20.0)), Some(Moneyness::OutOfTheMoney));
    }

    #[test]
    fn a_card_is_badged_by_what_it_holds() {
        let grouped = cards(&report());
        let nu = grouped.iter().find(|card| card.ticker == "NU").expect("NU");
        assert_eq!(badge(nu, None), Badge::CoveredCalls);
        let sofi = grouped
            .iter()
            .find(|card| card.ticker == "SOFI")
            .expect("SOFI");
        assert_eq!(badge(sofi, None), Badge::CoveredCalls);

        let mut short = report();
        short.positions.retain(|position| position.symbol != "SOFI");
        short.options[1].contracts = 3.0;
        let grouped = cards(&short);
        let sofi = grouped
            .iter()
            .find(|card| card.ticker == "SOFI")
            .expect("SOFI");
        assert_eq!(badge(sofi, None), Badge::ShortCalls);

        let puts = ParsedPositions {
            options: vec![option("NU", OptionRight::Put, 18.0, 1.0, 1.0, 20)],
            ..ParsedPositions::default()
        };
        let grouped = cards(&puts);
        assert_eq!(badge(&grouped[0], None), Badge::ShortPuts);
        assert_eq!(
            badge(&grouped[0], Some(&nav(1_000.0, Some(1_800.0)))),
            Badge::CashSecuredPuts
        );

        let shares = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.0))],
            ..ParsedPositions::default()
        };
        assert_eq!(badge(&cards(&shares)[0], None), Badge::Shares);
        let short_shares = ParsedPositions {
            positions: vec![stock("NU", -300.0, 12.0, Some(13.0))],
            ..ParsedPositions::default()
        };
        assert_eq!(badge(&cards(&short_shares)[0], None), Badge::ShortShares);
    }

    /// The account header's counts: the positions the statement lists, the options still short, and
    /// the ones expiring in the next 30 days.
    #[test]
    fn the_counts_are_what_the_statement_still_holds() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.0))],
            options: vec![
                option("NU", OptionRight::Call, 18.0, 1.0, 1.0, 5),
                option("SOFI", OptionRight::Call, 15.0, 1.0, 1.0, 30),
                option("GRAB", OptionRight::Call, 5.0, 1.0, 1.0, 60),
            ],
            ..ParsedPositions::default()
        };
        let counts = counts(&report, at(0));
        assert_eq!(counts.positions, 1);
        assert_eq!(counts.short_options, 3);
        assert_eq!(counts.expiring, 2);
    }

    /// The attention list raises the options about to expire, and the option that is in the money
    /// comes first and in red.
    #[test]
    fn attention_raises_an_expiry_and_the_option_in_the_money_first() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(16.0))],
            options: vec![
                option("NU", OptionRight::Call, 15.0, 1.0, 1.0, 3),
                option("SOFI", OptionRight::Call, 15.0, 1.0, 1.0, 20),
            ],
            ..ParsedPositions::default()
        };
        let items = attention(&report, None, None, at(0));
        assert_eq!(items[0].severity, Severity::Red, "{items:#?}");
        assert!(items[0].headline.contains("in the money"), "{items:#?}");
        assert!(
            items
                .iter()
                .any(|item| item.headline.contains("within 7 days")),
            "{items:#?}"
        );
        assert!(
            items
                .iter()
                .all(|item| item.severity != Severity::Red || item.priority == 0)
        );
    }

    /// A group that is a quarter of the account is raised, and one in another currency is not: no
    /// weight is invented without a conversion.
    #[test]
    fn attention_raises_a_heavy_group_only_when_it_has_a_weight() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.0))],
            ..ParsedPositions::default()
        };
        let items = attention(&report, Some(&nav(1_000.0, None)), None, at(0));
        assert!(
            items.iter().any(|item| item.headline.contains("NU")),
            "{items:#?}"
        );
        let mut euros = nav(1_000.0, None);
        euros.currency = "EUR".to_owned();
        let items = attention(&report, Some(&euros), None, at(0));
        assert!(
            !items.iter().any(|item| item.headline.contains("NU")),
            "{items:#?}"
        );
    }

    /// A statement read more than a week ago asks to be refreshed, an unread row and a position
    /// without a mark are named, and no more than four items are shown.
    #[test]
    fn attention_covers_a_stale_statement_and_incomplete_rows() {
        let mut report = ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.0)),
                stock("PATH", 250.0, 18.0, None),
            ],
            unreadable: 2,
            ..ParsedPositions::default()
        };
        report.skipped.push(degenview_broker_core::Skipped {
            symbol: "EUR.USD".to_owned(),
            category: AssetCategory::Other("CASH".to_owned()),
            reason: degenview_broker_core::SkipReason::NotAChartable,
        });
        let items = attention(&report, None, Some(at(-9)), at(0));
        assert!(
            items.iter().any(|item| item.action == Action::Refresh),
            "{items:#?}"
        );
        assert!(
            items
                .iter()
                .any(|item| item.headline.contains("no statement mark")),
            "{items:#?}"
        );
        assert!(
            items.iter().any(|item| item.headline.contains("no chart")),
            "{items:#?}"
        );
        assert!(items.len() <= 4, "{items:#?}");
    }

    /// A statement with nothing to raise draws no attention card, and no rows is not a problem.
    #[test]
    fn an_empty_statement_raises_nothing() {
        assert!(attention(&ParsedPositions::default(), None, None, at(0)).is_empty());
    }

    /// Two lots of one ticker add up: the quantity, the cost and the gain at the statement's mark.
    #[test]
    fn a_group_adds_up_its_lots() {
        let report = ParsedPositions {
            positions: vec![
                stock("NU", 100.0, 10.0, Some(12.0)),
                stock("NU", 200.0, 13.0, Some(12.0)),
            ],
            ..ParsedPositions::default()
        };
        let card = &cards(&report)[0];
        assert_eq!(card.shares(), 300.0);
        assert_eq!(card.cost_basis(), Some(12.0));
        assert_eq!(card.mark(), Some(12.0));
        assert_eq!(card.value(), Some(3_600.0));
        assert_eq!(card.unrealized(), Some(0.0));
        assert_eq!(card.unrealized_percent(), Some(0.0));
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

    #[test]
    fn a_percentage_is_written_whole() {
        assert_eq!(whole_percent(0.0), "0%");
        assert_eq!(whole_percent(0.257), "26%");
        assert_eq!(whole_percent(1.0), "100%");
    }
}
