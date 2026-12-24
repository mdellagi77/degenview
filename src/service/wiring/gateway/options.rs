//! Option contracts on the program: bars, last prices, and the chain of a US share.
//!
//! A contract is built from its OCC symbol (`root`, expiry, right, strike), as every other
//! source's option is, and asked of the program as a SMART option in dollars. The chain reads the
//! listed expiries with `reqSecDefOptParams`, the contracts of one date with `contract_details`,
//! and each contract's quote from a short market-data stream carrying its open interest and
//! greeks. The program limits how many market-data streams a connection may hold at once, so a
//! wide chain asks for the strikes nearest the underlying's price and never more than [`KEPT`].

use super::bars;
use super::{TwsGateway, wire_error};
use degenview_market::ports::gateway::{
    Bar, Error, OptionBarsRequest, OptionChainData, OptionChainQuote, OptionPrice,
};
use degenview_market_core::calendar::{civil_from_days, days_from_civil};
use degenview_market_core::market::option::{OptionContract, Right};
use ibapi::client::blocking::Subscription;
use ibapi::contracts::tick_types::TickType;
use ibapi::contracts::{Contract, ExpirationDate, OptionRight, SecurityType};
use ibapi::market_data::realtime::{GenericTick, TickTypes};
use ibapi::subscriptions::SubscriptionItem;
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a chain waits for the program's ticks before keeping what came.
const CHAIN_WITHIN: Duration = Duration::from_secs(4);
/// How long a wide chain waits for the underlying's price before choosing its strikes.
const PICK_WITHIN: Duration = Duration::from_secs(2);
/// The most option streams one chain opens at once: the program's account allows about a hundred
/// market-data lines, and the chain leaves room for the underlying, the watchlist and a second
/// chain.
const KEPT: usize = 40;
/// The standard contract multiplier the chain lists; adjusted contracts are another shape.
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
    let contract = contract(request.contract)?;
    bars::bars_for(
        gateway,
        format!("opt:{}", request.symbol),
        &contract,
        request.length,
        degenview_market_core::market::session::SessionMode::Regular,
        request.before_ms,
        request.count,
    )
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

/// An underlying stock's chain: every listed expiry, the contracts of the chosen date, and their
/// quoted premiums, volume, open interest and implied volatility.
pub(super) fn option_chain(
    gateway: &TwsGateway,
    underlying: &str,
    expiry: Option<i64>,
) -> Result<OptionChainData, Error> {
    let symbol = underlying.trim().to_uppercase();
    let tws_symbol = symbol.replace('.', " ");
    let stock = Contract::stock(tws_symbol.as_str())
        .on_exchange("SMART")
        .in_currency("USD")
        .build();
    let found = gateway.call(|client| client.contract_details(&stock).fetch())?;
    let Some(details) = found.into_iter().next() else {
        return Err(unknown());
    };
    let stock_contract = details.contract;
    if stock_contract.security_type != Some(SecurityType::Stock) {
        return Err(unknown());
    }
    let chains = gateway.call(|client| {
        client
            .option_chain(
                stock_contract.symbol.as_str(),
                SecurityType::Stock,
                stock_contract.contract_id,
            )
            .fetch()
    })?;
    let mut expiries: Vec<i64> = chains
        .iter()
        .filter(|chain| chain.multiplier == STANDARD_MULTIPLIER)
        .flat_map(|chain| chain.expirations.iter())
        .filter_map(|expiry| expiry.date())
        .map(|date| {
            days_from_civil(
                i64::from(date.year()),
                i64::from(date.month()),
                i64::from(date.day()),
            )
        })
        .collect();
    expiries.sort_unstable();
    expiries.dedup();
    let today = today_day();
    let chosen = match expiry {
        Some(day) => expiries.contains(&day).then_some(day),
        None => expiries.iter().copied().find(|day| *day >= today),
    };
    let Some(chosen) = chosen else {
        return Ok(OptionChainData {
            underlying: symbol,
            underlying_price: None,
            expiries,
            expiry: None,
            calls: Vec::new(),
            puts: Vec::new(),
        });
    };

    let (year, month, day) = civil_from_days(chosen);
    let year = u16::try_from(year)
        .ok()
        .filter(|year| *year <= 9999)
        .ok_or_else(|| Error::Malformed(format!("option expiry {year} is out of range")))?;
    let month = u8::try_from(month).map_err(|error| Error::Malformed(error.to_string()))?;
    let day = u8::try_from(day).map_err(|error| Error::Malformed(error.to_string()))?;
    let date = ExpirationDate::new(year, month, day)
        .map_err(|error| Error::Malformed(error.to_string()))?;
    let query = Contract::options_on(&stock_contract)
        .map_err(|error| Error::Malformed(error.to_string()))?
        .expiring(date);
    let rows = gateway.call(|client| client.option_contracts(query))?;

    let root: String = stock_contract
        .symbol
        .to_string()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect();
    if root.is_empty() {
        return Err(unknown());
    }
    let expiry_text = format!("{:02}{:02}{:02}", year.rem_euclid(100), month, day);
    let mut contracts = BTreeMap::new();
    for row in rows {
        let contract = row.contract;
        if contract
            .security_type
            .as_ref()
            .is_some_and(|security_type| *security_type != SecurityType::Option)
        {
            continue;
        }
        let Some(strike) = contract
            .strike
            .filter(|strike| strike.is_finite() && *strike > 0.0)
        else {
            continue;
        };
        let right = match contract.right {
            Some(OptionRight::Call) => Right::Call,
            Some(OptionRight::Put) => Right::Put,
            None => continue,
        };
        let thousandths = (strike * 1000.0).round();
        if !(1.0..=99_999_999.0).contains(&thousandths) {
            continue;
        }
        let letter = match right {
            Right::Call => 'C',
            Right::Put => 'P',
        };
        let occ = format!("{root}{expiry_text}{letter}{:08}", thousandths as u64);
        contracts.entry(occ.clone()).or_insert(ChainContract {
            contract,
            strike,
            right,
            symbol: occ,
        });
    }
    if contracts.is_empty() {
        return Ok(OptionChainData {
            underlying: symbol,
            underlying_price: None,
            expiries,
            expiry: None,
            calls: Vec::new(),
            puts: Vec::new(),
        });
    }
    let mut contracts: Vec<ChainContract> = contracts.into_values().collect();
    contracts.sort_by(|a, b| {
        a.strike
            .total_cmp(&b.strike)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });

    let client = gateway.client()?;
    let underlying_subscription = client
        .market_data(&stock_contract)
        .subscribe()
        .map_err(|error| wire_error(error, || gateway.address()))?;
    let mut underlying_prices = UnderlyingPrice::default();
    if contracts.len() > KEPT {
        let deadline = Instant::now() + PICK_WITHIN;
        while Instant::now() < deadline && underlying_prices.value().is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match underlying_subscription.next_timeout(remaining) {
                Some(Ok(SubscriptionItem::Data(tick))) => underlying_prices.apply_tick(tick),
                Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => break,
                Some(Ok(_)) => {}
                Some(Err(_)) | None => break,
            }
        }
        let center = underlying_prices
            .value()
            .unwrap_or_else(|| contracts[contracts.len() / 2].strike);
        contracts.sort_by(|a, b| {
            (a.strike - center)
                .abs()
                .total_cmp(&(b.strike - center).abs())
                .then_with(|| a.symbol.cmp(&b.symbol))
        });
        contracts.truncate(KEPT);
        contracts.sort_by(|a, b| {
            a.strike
                .total_cmp(&b.strike)
                .then_with(|| a.symbol.cmp(&b.symbol))
        });
    }

    let mut streams: Vec<OptionStream> = Vec::with_capacity(contracts.len());
    let mut subscribe_error = None;
    for contract in contracts {
        match client
            .market_data(&contract.contract)
            .add_generic_tick(GenericTick::OPTION_OPEN_INTEREST)
            .add_generic_tick(GenericTick::OPTION_VOLUME)
            .subscribe()
        {
            Ok(subscription) => streams.push(OptionStream {
                contract,
                subscription,
                quote: QuoteState::default(),
                failed: false,
            }),
            Err(error) => {
                if subscribe_error.is_none() {
                    subscribe_error = Some(wire_error(error, || gateway.address()));
                }
            }
        }
    }
    if streams.is_empty() {
        return Err(subscribe_error.unwrap_or(Error::TimedOut));
    }

    let deadline = Instant::now() + CHAIN_WITHIN;
    let mut first_error = None;
    loop {
        loop {
            match underlying_subscription.try_next() {
                Some(Ok(SubscriptionItem::Data(tick))) => underlying_prices.apply_tick(tick),
                Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => break,
                Some(Ok(_)) => {}
                Some(Err(_)) => break,
                None => break,
            }
        }
        for stream in &mut streams {
            if stream.failed {
                continue;
            }
            loop {
                let Some(item) = stream.subscription.try_next() else {
                    break;
                };
                match item {
                    Ok(SubscriptionItem::Data(tick)) => {
                        stream.quote.apply_tick(tick, &mut underlying_prices)
                    }
                    Ok(SubscriptionItem::Notice(notice)) => {
                        if notice.is_error() {
                            if first_error.is_none() {
                                first_error =
                                    Some(wire_error(ibapi::Error::Notice(notice), || {
                                        gateway.address()
                                    }));
                            }
                            stream.failed = true;
                            break;
                        }
                    }
                    Ok(SubscriptionItem::Gap(_)) => {}
                    Err(error) => {
                        if first_error.is_none() {
                            first_error = Some(wire_error(error, || gateway.address()));
                        }
                        stream.failed = true;
                        break;
                    }
                }
            }
        }
        if streams
            .iter()
            .all(|stream| stream.quote.ready() || stream.failed)
            || Instant::now() >= deadline
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    if !streams.iter().any(|stream| stream.quote.received) {
        return Err(first_error.unwrap_or(Error::TimedOut));
    }

    let underlying_price = underlying_prices.value();
    let mut calls = Vec::new();
    let mut puts = Vec::new();
    for stream in streams {
        let OptionStream {
            contract, quote, ..
        } = stream;
        let in_the_money = underlying_price.is_some_and(|price| match contract.right {
            Right::Call => contract.strike < price,
            Right::Put => contract.strike > price,
        });
        let quote = OptionChainQuote {
            symbol: contract.symbol,
            strike: contract.strike,
            last: quote.last,
            bid: quote.bid,
            ask: quote.ask,
            volume: quote.volume,
            open_interest: quote.open_interest,
            implied_volatility: quote.implied_volatility(),
            in_the_money,
        };
        match contract.right {
            Right::Call => calls.push(quote),
            Right::Put => puts.push(quote),
        }
    }
    calls.sort_by(|a, b| {
        a.strike
            .total_cmp(&b.strike)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    puts.sort_by(|a, b| {
        a.strike
            .total_cmp(&b.strike)
            .then_with(|| a.symbol.cmp(&b.symbol))
    });
    Ok(OptionChainData {
        underlying: symbol,
        underlying_price,
        expiries,
        expiry: Some(chosen),
        calls,
        puts,
    })
}

/// One listed option contract of a chain, with the contract the program resolves.
#[derive(Clone)]
struct ChainContract {
    contract: Contract,
    strike: f64,
    right: Right,
    symbol: String,
}

struct OptionStream {
    contract: ChainContract,
    subscription: Subscription<TickTypes>,
    quote: QuoteState,
    failed: bool,
}

/// What a chain has read of one contract's quote so far.
#[derive(Default)]
struct QuoteState {
    last: Option<f64>,
    bid: Option<f64>,
    ask: Option<f64>,
    volume: Option<u64>,
    open_interest: Option<u64>,
    model_iv: Option<f64>,
    last_iv: Option<f64>,
    bid_iv: Option<f64>,
    ask_iv: Option<f64>,
    received: bool,
}

impl QuoteState {
    fn implied_volatility(&self) -> Option<f64> {
        [self.model_iv, self.last_iv, self.bid_iv, self.ask_iv]
            .into_iter()
            .flatten()
            .next()
    }

    fn ready(&self) -> bool {
        self.implied_volatility().is_some()
            && (self.last.is_some() || self.bid.is_some() || self.ask.is_some())
    }

    fn apply_tick(&mut self, tick: TickTypes, underlying: &mut UnderlyingPrice) {
        match tick {
            TickTypes::Price(tick) => self.apply_price(tick.tick_type, tick.price),
            TickTypes::PriceSize(tick) => self.apply_price(tick.price_tick_type, tick.price),
            TickTypes::Size(tick) => self.apply_size(tick.tick_type, tick.size),
            TickTypes::OptionComputation(computation) => {
                let iv = computation
                    .implied_volatility
                    .filter(|value| value.is_finite() && *value > 0.0);
                match computation.tick_type {
                    TickType::ModelOption | TickType::DelayedModelOption => {
                        if iv.is_some() {
                            self.model_iv = iv;
                        }
                    }
                    TickType::LastOption | TickType::DelayedLastOption => {
                        if iv.is_some() {
                            self.last_iv = iv;
                        }
                    }
                    TickType::BidOption | TickType::DelayedBidOption => {
                        if iv.is_some() {
                            self.bid_iv = iv;
                        }
                    }
                    TickType::AskOption | TickType::DelayedAskOption => {
                        if iv.is_some() {
                            self.ask_iv = iv;
                        }
                    }
                    _ => {}
                }
                if let Some(price) = computation
                    .underlying_price
                    .filter(|value| value.is_finite() && *value > 0.0)
                {
                    underlying.see_computed(price);
                }
                if iv.is_some() || computation.underlying_price.is_some() {
                    self.received = true;
                }
            }
            _ => {}
        }
    }

    fn apply_price(&mut self, kind: TickType, price: f64) {
        if !price.is_finite() || price <= 0.0 {
            return;
        }
        match kind {
            TickType::Last | TickType::DelayedLast => {
                self.last = Some(price);
                self.received = true;
            }
            TickType::Bid | TickType::DelayedBid => {
                self.bid = Some(price);
                self.received = true;
            }
            TickType::Ask | TickType::DelayedAsk => {
                self.ask = Some(price);
                self.received = true;
            }
            _ => {}
        }
    }

    fn apply_size(&mut self, kind: TickType, size: f64) {
        if !size.is_finite() || size < 0.0 {
            return;
        }
        let count = size.round() as u64;
        match kind {
            TickType::Volume
            | TickType::DelayedVolume
            | TickType::OptionCallVolume
            | TickType::OptionPutVolume => {
                self.volume = Some(count);
                self.received = true;
            }
            TickType::OptionCallOpenInterest | TickType::OptionPutOpenInterest => {
                self.open_interest = Some(count);
                self.received = true;
            }
            _ => {}
        }
    }
}

/// The underlying's price, from its stream or from the option model's computation.
#[derive(Default)]
struct UnderlyingPrice {
    last: Option<f64>,
    close: Option<f64>,
    computed: Option<f64>,
}

impl UnderlyingPrice {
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
            _ => {}
        }
    }

    fn see_computed(&mut self, price: f64) {
        if price.is_finite() && price > 0.0 {
            self.computed = Some(price);
        }
    }

    fn value(&self) -> Option<f64> {
        self.last.or(self.computed).or(self.close)
    }
}

fn today_day() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| (since.as_secs() / 86_400) as i64)
        .unwrap_or(0)
}

fn unknown() -> Error {
    Error::Refused {
        code: 200,
        message: "No security definition has been found for the request".to_owned(),
    }
}
