//! History and the newest bars.
//!
//! A chart's newest bars come from one `keepUpToDate` request per chart and bar size, kept while
//! the chart asks for them: the first ask sends it and waits for the bars, later asks (every few
//! seconds) are answered from what it has streamed since. Older pages are one request each, ending
//! where the chart's oldest bar begins.

use super::{TwsGateway, wire_error};
use degenview_market::ports::gateway::{Bar, BarsRequest, Error, Stamp};
use degenview_market_core::Timeframe;
use degenview_market_core::lock::lock;
use degenview_market_core::market::session::SessionMode;
use ibapi::contracts::{Contract, SecurityType};
use ibapi::market_data::TradingHours;
use ibapi::market_data::historical::{
    BarSize, BarTimestamp, HistoricalDataFrame, ToDuration, WhatToShow,
};
use ibapi::subscriptions::SubscriptionItem;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use time::OffsetDateTime;

/// Seconds of a regular US session: 09:30 to 16:00.
const SESSION_SECONDS: u64 = 23_400;
/// Seconds of an extended US session: 04:00 to 20:00.
const EXTENDED_SESSION_SECONDS: u64 = 57_600;
/// The longest the program lets a request be said in days.
const MOST_DAYS: u64 = 365;
/// Days since 1970 of the Julian day number 0 offset.
const JULIAN_DAY_OF_EPOCH: i64 = 2_440_588;
/// How many times further back an option is asked: a thin contract has bars missing, and a page
/// short of its count is taken for the start of the history.
const OPTION_REACH: usize = 3;
/// How long the first answer of a request may take.
const FIRST_ANSWER_WITHIN: Duration = Duration::from_secs(40);
/// How long a kept request stays when no chart asks for it.
const KEPT_IDLE: Duration = Duration::from_secs(150);
/// The most requests kept at once: the program limits what a connection streams.
const KEPT: usize = 6;

pub(super) type LiveKey = (String, Timeframe, SessionMode);

/// The newest bars of one chart, current while a thread reads the program's updates into them.
pub(super) struct Live {
    bars: std::sync::Mutex<BTreeMap<i64, Bar>>,
    /// How many bars the first answer held at most: a chart asking for more asks again.
    held: AtomicUsize,
    touched: std::sync::Mutex<Instant>,
    stopped: AtomicBool,
}

impl Live {
    fn touch(&self) {
        *lock(&self.touched) = Instant::now();
    }

    fn usable_for(&self, count: usize) -> bool {
        !self.stopped.load(Ordering::Relaxed) && self.held.load(Ordering::Relaxed) >= count
    }

    fn newest(&self, count: usize) -> Vec<Bar> {
        let bars = lock(&self.bars);
        let skip = bars.len().saturating_sub(count);
        bars.values().skip(skip).cloned().collect()
    }

    fn put(&self, bar: Bar) {
        lock(&self.bars).insert(key(bar.stamp), bar);
    }
}

fn key(stamp: Stamp) -> i64 {
    match stamp {
        Stamp::Instant(ms) => ms,
        Stamp::Day(day) => day,
    }
}

pub(super) fn bars(gateway: &TwsGateway, request: &BarsRequest<'_>) -> Result<Vec<Bar>, Error> {
    let contract = contract(request.ticker);
    bars_for(
        gateway,
        request.ticker.to_owned(),
        &contract,
        request.length,
        request.session,
        request.before_ms,
        request.count,
    )
}

/// The bars of one contract, share or option, under `live_key`: one `keepUpToDate` request per
/// key, bar size and session while the newest bars are asked for.
pub(super) fn bars_for(
    gateway: &TwsGateway,
    live_key: String,
    contract: &Contract,
    length: Timeframe,
    session: SessionMode,
    before_ms: Option<i64>,
    count: usize,
) -> Result<Vec<Bar>, Error> {
    let size = bar_size(length)?;
    let live_key = (live_key, length, session);
    match before_ms {
        None => newest(gateway, live_key, contract, length, size, session, count),
        Some(before_ms) => older(gateway, contract, length, size, session, count, before_ms),
    }
}

fn contract(ticker: &str) -> Contract {
    Contract::stock(ticker)
        .on_exchange("SMART")
        .in_currency("USD")
        .build()
}

fn bar_size(length: Timeframe) -> Result<BarSize, Error> {
    Ok(if length == Timeframe::MINUTE_1 {
        BarSize::Min
    } else if length == Timeframe::MINUTE_5 {
        BarSize::Min5
    } else if length == Timeframe::MINUTE_15 {
        BarSize::Min15
    } else if length == Timeframe::MINUTE_30 {
        BarSize::Min30
    } else if length == Timeframe::DAY_1 {
        BarSize::Day
    } else {
        return Err(Error::Malformed(format!(
            "no {} bars from Interactive Brokers",
            length.label()
        )));
    })
}

/// How far back the program is asked for `count` bars: whole days, with two to spare for the
/// holidays and half days that hold fewer.
fn duration(
    length: Timeframe,
    count: usize,
    session: SessionMode,
) -> ibapi::market_data::historical::Duration {
    if length == Timeframe::DAY_1 {
        // Calendar days: five of every seven are sessions.
        let days = count * 7 / 5 + 7;
        return if days > 360 {
            ((days / 250 + 1) as i32).years()
        } else {
            (days as i32).days()
        };
    }
    let seconds = count as u64 * (length.nominal_ms() as u64 / 1000);
    let session_seconds = if session.is_regular() {
        SESSION_SECONDS
    } else {
        EXTENDED_SESSION_SECONDS
    };
    let days = (seconds.div_ceil(session_seconds) + 2).min(MOST_DAYS);
    (days as i32).days()
}

fn trading_hours(session: SessionMode) -> TradingHours {
    if session.is_regular() {
        TradingHours::Regular
    } else {
        TradingHours::Extended
    }
}

/// How many bars' worth of time to ask for, for `count` bars of `contract`: options reach further
/// back because a thin contract's pages come back short.
fn reach(contract: &Contract, count: usize) -> usize {
    if contract.security_type == Some(SecurityType::Option) {
        count.saturating_mul(OPTION_REACH)
    } else {
        count
    }
}

fn newest(
    gateway: &TwsGateway,
    live_key: LiveKey,
    contract: &Contract,
    length: Timeframe,
    size: BarSize,
    session: SessionMode,
    count: usize,
) -> Result<Vec<Bar>, Error> {
    if let Some(live) = lock(&gateway.live).get(&live_key).cloned()
        && live.usable_for(count)
    {
        live.touch();
        return Ok(live.newest(count));
    }
    // A request that cannot serve this ask is replaced; it ends with its thread.
    if let Some(old) = lock(&gateway.live).remove(&live_key) {
        old.stopped.store(true, Ordering::Relaxed);
    }
    gateway.wait_for_history_turn();
    let wanted = count.max(1);
    let subscription = gateway.call(|client| {
        client
            .historical_data(contract, size)
            .duration(duration(length, reach(contract, wanted), session))
            .what_to_show(WhatToShow::Trades)
            .trading_hours(trading_hours(session))
            .subscribe_with_updates()
    })?;
    let address = gateway.address();
    let asked = Instant::now();
    let first = loop {
        // In slices, so that a program that quits meanwhile is noticed.
        match subscription.next_timeout(Duration::from_secs(2)) {
            Some(Ok(SubscriptionItem::Data(HistoricalDataFrame::Bars(bars)))) => break bars,
            Some(Ok(SubscriptionItem::Notice(notice))) if notice.is_error() => {
                return Err(Error::Refused {
                    code: notice.code,
                    message: notice.message,
                });
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(wire_error(error, || address.clone())),
            None if !gateway.is_up() => return Err(Error::NotRunning(address)),
            None if asked.elapsed() >= FIRST_ANSWER_WITHIN => return Err(Error::TimedOut),
            None => {}
        }
    };
    let live = Arc::new(Live {
        bars: std::sync::Mutex::new(BTreeMap::new()),
        held: AtomicUsize::new(wanted),
        touched: std::sync::Mutex::new(Instant::now()),
        stopped: AtomicBool::new(false),
    });
    for bar in first.iter().filter_map(bar) {
        live.put(bar);
    }
    let answer = live.newest(count);
    keep(gateway, live_key, live, subscription);
    Ok(answer)
}

/// Reads the program's updates into `live` until nobody asks for it.
fn keep(
    gateway: &TwsGateway,
    live_key: LiveKey,
    live: Arc<Live>,
    subscription: ibapi::client::blocking::Subscription<HistoricalDataFrame>,
) {
    {
        let mut kept = lock(&gateway.live);
        while kept.len() >= KEPT {
            let Some(oldest) = kept
                .iter()
                .min_by_key(|(_, held)| *lock(&held.touched))
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(held) = kept.remove(&oldest) {
                held.stopped.store(true, Ordering::Relaxed);
            }
        }
        kept.insert(live_key, live.clone());
    }
    let _ = std::thread::Builder::new()
        .name("ibkr-live-bars".to_owned())
        .spawn(move || {
            while !live.stopped.load(Ordering::Relaxed)
                && lock(&live.touched).elapsed() < KEPT_IDLE
                && !subscription.is_terminated()
            {
                match subscription.next_timeout(Duration::from_secs(2)) {
                    Some(Ok(SubscriptionItem::Data(HistoricalDataFrame::Update(update)))) => {
                        if let Some(update) = bar(&update) {
                            live.put(update);
                        }
                    }
                    Some(Ok(SubscriptionItem::Data(_) | SubscriptionItem::Notice(_))) => {}
                    // A gap in the stream or an error: the bars may have missed some, so the
                    // next ask starts it again.
                    Some(Ok(SubscriptionItem::Gap(_)) | Err(_)) => break,
                    None => {}
                }
            }
            live.stopped.store(true, Ordering::Relaxed);
            // Dropping the subscription cancels the request at the program.
        });
}

fn older(
    gateway: &TwsGateway,
    contract: &Contract,
    length: Timeframe,
    size: BarSize,
    session: SessionMode,
    count: usize,
    before_ms: i64,
) -> Result<Vec<Bar>, Error> {
    let end = OffsetDateTime::from_unix_timestamp_nanos(i128::from(before_ms) * 1_000_000)
        .map_err(|error| Error::Malformed(error.to_string()))?;
    gateway.wait_for_history_turn();
    let data = gateway.call(|client| {
        client
            .historical_data(contract, size)
            .duration(duration(length, reach(contract, count.max(1)), session))
            .ending(end)
            .what_to_show(WhatToShow::Trades)
            .trading_hours(trading_hours(session))
            .fetch()
    })?;
    Ok(data.bars.iter().filter_map(bar).collect())
}

/// A bar of the program as the port has it.
fn bar(bar: &ibapi::market_data::historical::Bar) -> Option<Bar> {
    let stamp = match bar.date {
        BarTimestamp::DateTime(at) => Stamp::Instant(at.unix_timestamp() * 1000),
        BarTimestamp::Date(date) => {
            Stamp::Day(i64::from(date.to_julian_day()) - JULIAN_DAY_OF_EPOCH)
        }
    };
    Some(Bar {
        stamp,
        open: bar.open,
        high: bar.high,
        low: bar.low,
        close: bar.close,
        volume: bar.volume,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_never_more_than_a_year_in_days() {
        // A full page of an option's half hours reaches past a year of sessions.
        assert_eq!(
            duration(Timeframe::MINUTE_30, 6_000, SessionMode::Regular).to_string(),
            "365 D"
        );
    }

    #[test]
    fn an_option_reaches_further_back_than_a_share_for_the_same_count() {
        let share = Contract::stock("AAPL").build();
        let option = Contract {
            security_type: Some(SecurityType::Option),
            ..Contract::default()
        };
        assert_eq!(reach(&share, 10), 10);
        assert_eq!(reach(&option, 10), 30);
    }
}
