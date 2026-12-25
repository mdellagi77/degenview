//! The options of a share: chart bars and marks, and the dates, contracts and marks a chain lists.
//!
//! A contract is built from its OCC symbol (`root`, expiry, right, strike), as every other
//! source's option is, and asked of the program as a SMART option in dollars. The chain reads the
//! listed expiries with `reqSecDefOptParams`, the contracts of one date with `contract_details`,
//! and each contract's mark from a short market-data stream carrying its open interest and option
//! computations. The program limits how many market-data streams a connection may hold at once, so
//! a wide chain marks only the strikes nearest the underlying's price.

use super::bars;
use super::{TwsGateway, wire_error};
use degenview_market::ports::gateway::{
    Bar, BarsRequest, Error, OptionBarsRequest, OptionMark, OptionPrice,
};
use degenview_market_core::calendar::{civil_from_days, days_from_civil};
use degenview_market_core::market::option::{self, OptionContract, Right};
use degenview_market_core::market::session::SessionMode;
use ibapi::client::blocking::Subscription;
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::realtime::{GenericTick, TickTypes};
use ibapi::subscriptions::SubscriptionItem;
use std::time::{Duration, Instant};

/// How long the marks of a chain may take to arrive.
const MARKS_WITHIN: Duration = Duration::from_secs(4);
/// How often the streams are read while they arrive.
const READ_EVERY: Duration = Duration::from_millis(100);
/// The program's sizes of a standard contract.
const STANDARD_MULTIPLIER: &str = "100";

/// The program's contract for an option, from its OCC symbol.
pub(super) fn contract(option: &OptionContract) -> Result<Contract, Error> {
    let (year, month, day) = civil_from_days(option.expiry_day);
    let year = u16::try_from(year)
        .ok()
        .filter(|year| *year <= 9999)
        .ok_or_else(|| Error::Malformed(format!("option expiry {year} is out of range")))?;
    let month = u8::try_from(month).map_err(|error| Error::Malformed(error.to_string()))?;
    let day = u8::try_from(day).map_err(|error| Error::Malformed(error.to_string()))?;
    let builder = match option.right {
        Right::Call => Contract::call(option.root.as_str()),
        Right::Put => Contract::put(option.root.as_str()),
    };
    builder
        .strike(option.strike())
        .expires_on(year, month, day)
        .on_exchange("SMART")
        .in_currency("USD")
        .multiplier(100.0)
        .build()
        .map_err(|error| Error::Malformed(error.to_string()))
}

/// The bars of an option contract, under a key of its own so they never share a share's stream.
pub(super) fn option_bars(
    gateway: &TwsGateway,
    request: &OptionBarsRequest<'_>,
) -> Result<Vec<Bar>, Error> {
    let _ = contract(request.contract)?;
    let bars = BarsRequest {
        ticker: request.symbol,
        length: request.length,
        session: SessionMode::Regular,
        before_ms: request.before_ms,
        count: request.count,
    };
    bars::bars(gateway, &bars)
}

/// The last trade, the close before it and the bid and ask of each option contract, from one
/// short stream each. All streams of a round run together under one deadline, so a quiet contract
/// cannot hold the rest back.
pub(super) fn option_prices(
    gateway: &TwsGateway,
    contracts: &[(&str, &OptionContract)],
) -> Result<Vec<OptionPrice>, Error> {
    if contracts.is_empty() {
        return Ok(Vec::new());
    }
    let client = gateway.client()?;
    let mut streams: Vec<PriceStream> = Vec::with_capacity(contracts.len());
    let mut first_error = None;
    for (symbol, option) in contracts {
        let contract = contract(option)?;
        match client.market_data(&contract).subscribe() {
            Ok(subscription) => streams.push(PriceStream {
                symbol: (*symbol).to_owned(),
                subscription,
                last: None,
                close: None,
                bid: None,
                ask: None,
                failed: false,
            }),
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(wire_error(error, || gateway.address()));
                }
            }
        }
    }
    if streams.is_empty() {
        return Err(first_error.unwrap_or(Error::TimedOut));
    }
    let deadline = Instant::now() + super::lookup::PRICE_WITHIN;
    loop {
        for stream in &mut streams {
            if stream.failed || stream.ready() {
                continue;
            }
            loop {
                let Some(item) = stream.subscription.try_next() else {
                    break;
                };
                match item {
                    Ok(SubscriptionItem::Data(tick)) => stream.apply_tick(tick),
                    Ok(SubscriptionItem::Notice(notice)) => {
                        if notice.is_error() {
                            stream.failed = true;
                            break;
                        }
                    }
                    Ok(SubscriptionItem::Gap(_)) => {}
                    Err(_) => {
                        stream.failed = true;
                        break;
                    }
                }
                if stream.ready() {
                    break;
                }
            }
        }
        if streams.iter().all(|stream| stream.ready() || stream.failed)
            || Instant::now() >= deadline
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let now_ms = super::lookup::now_ms();
    let closed = !degenview_market_core::market::session::is_open(now_ms);
    let mut prices = Vec::new();
    for stream in streams {
        let Some(last) = stream.last.or(stream.close) else {
            continue;
        };
        prices.push(OptionPrice {
            symbol: stream.symbol,
            last,
            previous_close: stream.close.filter(|_| stream.last.is_some()),
            bid: stream.bid,
            ask: stream.ask,
            at_ms: now_ms,
            closed,
        });
    }
    Ok(prices)
}

struct PriceStream {
    symbol: String,
    subscription: Subscription<TickTypes>,
    last: Option<f64>,
    close: Option<f64>,
    bid: Option<f64>,
    ask: Option<f64>,
    failed: bool,
}

impl PriceStream {
    fn ready(&self) -> bool {
        self.last.is_some() && self.close.is_some() && self.bid.is_some() && self.ask.is_some()
    }

    fn apply_tick(&mut self, tick: TickTypes) {
        let Some((kind, price)) = super::lookup::tick_price(tick) else {
            return;
        };
        if !price.is_finite() || price <= 0.0 {
            return;
        }
        match kind {
            TickType::Last | TickType::DelayedLast => self.last = Some(price),
            TickType::Close | TickType::DelayedClose => self.close = Some(price),
            TickType::Bid | TickType::DelayedBid => self.bid = Some(price),
            TickType::Ask | TickType::DelayedAsk => self.ask = Some(price),
            _ => {}
        }
    }
}

pub(super) fn expiries(gateway: &TwsGateway, ticker: &str) -> Result<Vec<i64>, Error> {
    let share = bars::contract(ticker);
    let found = gateway.call(|client| client.contract_details(&share).fetch())?;
    let Some(id) = found.first().map(|details| details.contract.contract_id) else {
        return Ok(Vec::new());
    };
    let chains =
        gateway.call(|client| client.option_chain(ticker, SecurityType::Stock, id).fetch())?;
    let mut days: Vec<i64> = chains
        .iter()
        .filter(|chain| chain.multiplier == STANDARD_MULTIPLIER)
        .flat_map(|chain| &chain.expirations)
        .filter_map(|expiry| expiry.date())
        .filter_map(|date| day_of(&date.to_string()))
        .collect();
    days.sort_unstable();
    days.dedup();
    Ok(days)
}

/// The day of the program's `YYYYMMDD`.
fn day_of(date: &str) -> Option<i64> {
    let number: i64 = date.parse().ok().filter(|_| date.len() == 8)?;
    Some(days_from_civil(
        number / 10_000,
        number / 100 % 100,
        number % 100,
    ))
}

pub(super) fn contracts(
    gateway: &TwsGateway,
    ticker: &str,
    expiry_day: i64,
) -> Result<Vec<String>, Error> {
    let (year, month, day) = civil_from_days(expiry_day);
    let wanted = Contract {
        symbol: ticker.into(),
        security_type: Some(SecurityType::Option),
        last_trade_date_or_contract_month: format!("{year}{month:02}{day:02}").parse().ok(),
        exchange: "SMART".into(),
        currency: "USD".into(),
        ..Contract::default()
    };
    let found = gateway.call(|client| client.contract_details(&wanted).fetch())?;
    // A contract adjusted for a split or a merger has a root of its own (`AAPL1`) and is not on a
    // hundred shares of this one.
    let root = ticker.replace(' ', "");
    let mut symbols: Vec<String> = found
        .iter()
        .map(|details| details.contract.local_symbol.to_string().replace(' ', ""))
        .filter(|symbol| option::parse(symbol).is_some_and(|contract| contract.root == root))
        .collect();
    symbols.sort_unstable();
    symbols.dedup();
    Ok(symbols)
}

/// One short stream a contract, all open at once, read until each has its figures or time is up.
pub(super) fn marks(gateway: &TwsGateway, symbols: &[&str]) -> Result<Vec<OptionMark>, Error> {
    if symbols.is_empty() {
        return Ok(Vec::new());
    }
    let client = gateway.client()?;
    let mut streams = Vec::new();
    for symbol in symbols {
        let Some(right) = option::parse(symbol).map(|contract| contract.right) else {
            continue;
        };
        let subscription = client
            .market_data(&bars::contract(symbol))
            .generic_ticks([GenericTick::OPTION_OPEN_INTEREST])
            .subscribe()
            .map_err(|error| wire_error(error, || gateway.address()))?;
        let mark = OptionMark {
            symbol: (*symbol).to_owned(),
            ..OptionMark::default()
        };
        streams.push((subscription, right, mark, false));
    }
    let asked = Instant::now();
    while asked.elapsed() < MARKS_WITHIN
        && streams.iter().any(|(.., mark, done)| !done && !whole(mark))
    {
        std::thread::sleep(READ_EVERY);
        for (subscription, right, mark, done) in &mut streams {
            while let Some(item) = subscription.try_next() {
                match item {
                    Ok(SubscriptionItem::Data(tick)) => take(mark, *right, tick),
                    Ok(SubscriptionItem::Notice(notice)) if !notice.is_error() => {}
                    // Refused (no subscription): this one has no mark.
                    _ => {
                        *done = true;
                        break;
                    }
                }
            }
        }
    }
    Ok(streams.into_iter().map(|(_, _, mark, _)| mark).collect())
}

fn whole(mark: &OptionMark) -> bool {
    mark.bid.is_some()
        && mark.ask.is_some()
        && mark.last.is_some()
        && mark.volume.is_some()
        && mark.open_interest.is_some()
}

fn take(mark: &mut OptionMark, right: Right, tick: TickTypes) {
    let price = |mark: &mut OptionMark, kind: TickType, price: f64| {
        if price > 0.0 {
            match kind {
                TickType::Bid | TickType::DelayedBid => mark.bid = Some(price),
                TickType::Ask | TickType::DelayedAsk => mark.ask = Some(price),
                TickType::Last | TickType::DelayedLast => mark.last = Some(price),
                _ => {}
            }
        }
    };
    match tick {
        TickTypes::Price(tick) => price(mark, tick.tick_type, tick.price),
        TickTypes::PriceSize(tick) => price(mark, tick.price_tick_type, tick.price),
        TickTypes::Size(tick) if tick.size >= 0.0 => {
            let size = Some(tick.size as u64);
            match (tick.tick_type, right) {
                (TickType::Volume | TickType::DelayedVolume, _) => mark.volume = size,
                (TickType::OptionCallOpenInterest, Right::Call)
                | (TickType::OptionPutOpenInterest, Right::Put) => mark.open_interest = size,
                _ => {}
            }
        }
        TickTypes::OptionComputation(computation) => {
            let is_option_iv = matches!(
                computation.tick_type,
                TickType::ModelOption
                    | TickType::DelayedModelOption
                    | TickType::LastOption
                    | TickType::DelayedLastOption
                    | TickType::BidOption
                    | TickType::DelayedBidOption
                    | TickType::AskOption
                    | TickType::DelayedAskOption
            );
            if is_option_iv
                && let Some(iv) = computation
                    .implied_volatility
                    .filter(|value| value.is_finite() && *value > 0.0)
            {
                mark.implied_volatility = Some(iv);
            }
        }
        _ => {}
    }
}
