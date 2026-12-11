//! The rate on a day: the newest stored one within a week before it, fetched by range when none is
//! stored or the newest was stored without a currency asked for.

use super::bitcoin::close_on;
use super::cache::{HISTORICAL_FILE, save};
use super::day::{DAY_MS, day_key, start_of_day};
use super::error::FxError;
use super::frankfurter::{QUOTES, RATES, parse_frankfurter};
use super::rate::{Conversion, cross_rate, is_btc_or_usd};
use super::{FxRateService, State, previous_business_day};
use crate::model::portfolio::PortfolioCurrency;
use std::collections::HashMap;

impl FxRateService {
    /// A rate for a statement's report date: that day's rate or the last business day before it,
    /// never a rate from further back. Bitcoin has no business days to keep, so it keeps the
    /// ordinary history; an IBKR account is in a fiat currency.
    pub(super) fn strict_historical_conversion(
        &self,
        state: &mut State,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        date: i64,
    ) -> Result<Conversion, FxError> {
        if from == PortfolioCurrency::Btc || to == PortfolioCurrency::Btc {
            return self.historical_conversion(state, from, to, date);
        }
        let report = start_of_day(date);
        // The oldest day this estimate may read: the report day itself, or the business day just
        // before it (Friday for a Monday or a weekend).
        let previous = previous_business_day(report);
        if let Some(found) = rate_on_day(state, from, to, report) {
            return Ok(found);
        }
        if let Some(found) = rate_on_day(state, from, to, previous) {
            return Ok(found);
        }
        // A cached rate older than the last business day is not the statement's rate: ask the
        // source for the window ending on the report date, so a holiday's last publication (the
        // business day before) wins over a stale week-old cache.
        self.fetch_historical_fiat(state, previous - 14 * DAY_MS, report)?;
        for day in [report, previous] {
            if let Some(found) = rate_on_day(state, from, to, day) {
                return Ok(Conversion {
                    is_cached: false,
                    ..found
                });
            }
        }
        Err(FxError::RateUnavailable {
            from,
            to,
            date_ms: Some(date),
        })
    }

    pub(super) fn historical_conversion(
        &self,
        state: &mut State,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        date: i64,
    ) -> Result<Conversion, FxError> {
        let requested = start_of_day(date);
        let involves_btc = from == PortfolioCurrency::Btc || to == PortfolioCurrency::Btc;
        let btc = if involves_btc {
            let history = self.refresh_bitcoin(state, false)?;
            close_on(&history, requested)
        } else {
            None
        };
        if involves_btc
            && is_btc_or_usd(from)
            && is_btc_or_usd(to)
            && let Some(rate) = cross_rate(from, to, &HashMap::new(), btc)
        {
            return Ok(Conversion {
                rate,
                observation_ms: requested,
                is_cached: false,
            });
        }
        if let Some(found) = self.stored_historical(state, from, to, requested, btc) {
            return Ok(found);
        }
        if let Err(error) = self.fetch_historical_fiat(state, requested - 7 * DAY_MS, requested) {
            // Offline, an older day of the week may still answer.
            return self
                .cached_historical(state, from, to, requested, btc)
                .ok_or(error);
        }
        match self.cached_historical(state, from, to, requested, btc) {
            Some(found) => Ok(Conversion {
                is_cached: false,
                ..found
            }),
            None => Err(FxError::RateUnavailable {
                from,
                to,
                date_ms: Some(date),
            }),
        }
    }

    /// What needs no fetch: the rate of the newest day stored within a week before `requested`.
    /// `None` also when that day lacks one of the currencies (stored by a version that asked for
    /// fewer), so an older day that has it does not stand in without the newer one being asked for.
    pub(super) fn stored_historical(
        &self,
        state: &State,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        requested: i64,
        btc_usd: Option<f64>,
    ) -> Option<Conversion> {
        let (observation_ms, rates) = (0..=7).find_map(|offset| {
            let candidate = requested - offset * DAY_MS;
            let rates = state.historical.rates_by_day.get(&day_key(candidate))?;
            Some((candidate, rates))
        })?;
        cross_rate(from, to, rates, btc_usd).map(|rate| Conversion {
            rate,
            observation_ms,
            is_cached: true,
        })
    }

    /// The newest stored rate within a week before `requested` that covers both currencies.
    pub(super) fn cached_historical(
        &self,
        state: &State,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        requested: i64,
        btc_usd: Option<f64>,
    ) -> Option<Conversion> {
        (0..=7).find_map(|offset| {
            let candidate = requested - offset * DAY_MS;
            let rates = state.historical.rates_by_day.get(&day_key(candidate))?;
            cross_rate(from, to, rates, btc_usd).map(|rate| Conversion {
                rate,
                observation_ms: candidate,
                is_cached: true,
            })
        })
    }

    pub(super) fn fetch_historical_fiat(
        &self,
        state: &mut State,
        start: i64,
        end: i64,
    ) -> Result<(), FxError> {
        let url = format!(
            "{RATES}?base=USD&quotes={QUOTES}&from={}&to={}",
            day_key(start),
            day_key(end)
        );
        let items = parse_frankfurter(&self.request(&url)?)?;
        for (date, quote, rate) in items {
            let Some(day) = date else {
                continue;
            };
            state
                .historical
                .rates_by_day
                .entry(day)
                .or_default()
                .insert(quote, rate);
        }
        save(&self.directory, HISTORICAL_FILE, &state.historical);
        Ok(())
    }
}

/// The rate stored for exactly `day`, if the cache has one that covers both currencies.
fn rate_on_day(
    state: &State,
    from: PortfolioCurrency,
    to: PortfolioCurrency,
    day: i64,
) -> Option<Conversion> {
    let rates = state.historical.rates_by_day.get(&day_key(day))?;
    cross_rate(from, to, rates, None).map(|rate| Conversion {
        rate,
        observation_ms: day,
        is_cached: true,
    })
}
