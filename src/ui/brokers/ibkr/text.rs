//! The words and figures the IBKR page writes, shared by the cards and the two summary tables: a
//! count as the statement holds it, a price and a sum of money, a contract read out of its symbol,
//! the side of a fill, a bond's percentage of face and the labels the option states.
//!
//! Nothing here draws: the cards, the Expiries table and Recent activity all write through the same
//! helpers, so one holding reads the same wherever it appears.

use super::derive::{Coverage, Moneyness};
use crate::format::{self, group_thousands};
use crate::i18n::{datetime, tr};
use crate::ui::kit;
use crate::ui::theme;
use degenview_broker_core::option::parse_occ;
use degenview_broker_core::{OptionRight, TradeSide};
use degenview_market_core::calendar::civil_from_days;
use eframe::egui::Color32;

/// A count as the statement holds it: `120`, `-40.5`, `2.5`, never `120.0000` — shares of a stock,
/// or the contracts of an option, which are counted the same way.
pub(super) fn shares(quantity: f64) -> String {
    let text = format!("{quantity:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    group_thousands(text)
}

/// `$1,204.60`, a sum of money in the position's own currency: cents, never the long tail a float
/// carries (`$4.306069999` is `$4.31`).
pub(super) fn money(value: f64, currency: &str) -> String {
    format::amount(value, currency)
}

/// A sum with its sign made explicit: `+$83,057.21`, `-$120.00`, `$0.00`. A year-to-date figure
/// reads better with the direction it went, which `format::amount` leaves to the minus sign.
pub(super) fn signed_money(value: f64, currency: &str) -> String {
    if value > 0.0 {
        format!("+{}", format::amount(value, currency))
    } else {
        format::amount(value, currency)
    }
}

/// `$11.26`, a share's cost in the position's own currency. A price is written the way the Portfolio
/// tab writes one: cents from one unit up, and up to eight decimals under it, so a penny stock still
/// reads `$0.00451` rather than `$0.00`.
pub(super) fn price(value: f64, currency: &str) -> String {
    if value == 0.0 || value.abs() >= 1.0 {
        format::amount(value, currency)
    } else {
        format::headline(value, currency, None)
    }
}

/// A gain or loss as a percentage, signed and to one decimal: `+12.2%`, `-3.0%`, `0.0%`.
pub(super) fn signed_percent(percent: f64) -> String {
    let rounded = (percent * 10.0).round() / 10.0;
    if rounded == 0.0 {
        "0.0%".to_owned()
    } else if rounded > 0.0 {
        format!("+{rounded:.1}%")
    } else {
        format!("{rounded:.1}%")
    }
}

/// A fraction as a whole percentage: `32%`.
pub(super) fn whole_percent(fraction: f64) -> String {
    format!("{:.0}%", (fraction * 100.0).round())
}

/// A captured share as one decimal of a percent: `82.4%`.
pub(super) fn captured_percent(fraction: f64) -> String {
    format!("{:.1}%", fraction * 100.0)
}

/// One option sensitivity to `places` decimals, never a negative zero: `0.42`, `-0.045`, `0.000`.
pub(super) fn greek(value: f64, places: usize) -> String {
    let text = format!("{value:.places$}");
    if text.starts_with('-')
        && text[1..]
            .chars()
            .all(|character| character == '0' || character == '.')
    {
        text[1..].to_owned()
    } else {
        text
    }
}

/// A contract's own words, for a row that has its parts and not the symbol: the underlying's
/// ticker, the strike, the right and the day it expires — `SOFI 15 Call · Jan 15, 2027`.
pub(super) fn contract_parts(
    underlying: &str,
    right: OptionRight,
    strike: f64,
    expiry_day: i64,
) -> String {
    let strike = strike_text(strike);
    let (year, month, day) = civil_from_days(expiry_day);
    let expiry = datetime::date(year, month, day);
    match right {
        OptionRight::Call => tr!(
            "{underlying} {strike} Call · {expiry}",
            underlying = underlying,
            strike = strike,
            expiry = expiry
        ),
        OptionRight::Put => tr!(
            "{underlying} {strike} Put · {expiry}",
            underlying = underlying,
            strike = strike,
            expiry = expiry
        ),
    }
}

/// A contract named from the symbol a fill row carries, for a view that has no parsed `Trade`.
pub(super) fn contract_from_symbol(symbol: &str) -> String {
    let Some(contract) = parse_occ(symbol) else {
        return symbol.trim().to_owned();
    };
    contract_parts(
        &contract.underlying,
        contract.right,
        contract.strike,
        contract.expiry_day,
    )
}

/// A strike as a contract writes it: `450`, `202.5`, `0.5` — never `450.00`, which reads like a
/// price — and grouped where it runs to thousands.
pub(super) fn strike_text(strike: f64) -> String {
    let text = format!("{strike:.3}");
    group_thousands(text.trim_end_matches('0').trim_end_matches('.'))
}

/// The side a fill was on, in the language in use.
pub(super) fn side_label(side: TradeSide) -> &'static str {
    match side {
        TradeSide::Buy => tr!("Buy"),
        TradeSide::Sell => tr!("Sell"),
    }
}

/// A buy in the colour of a gain and a sell in the colour of a loss, as the Paper tables tag a side.
pub(super) fn side_tint(side: TradeSide) -> Color32 {
    match side {
        TradeSide::Buy => theme::UP,
        TradeSide::Sell => theme::DOWN,
    }
}

/// A bond's price as the statement quotes it — a percentage of its face value — to four decimals,
/// the trailing zeros dropped: `98.5156%`, `101.25%`, `100%`.
pub(super) fn bond_percent(price: f64) -> String {
    let text = format!("{price:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{}%", group_thousands(text))
}

/// A contract's own words with the contracts held before them, for the option cards:
/// `3 × SOFI 15 Call · Jan 15, 2027`.
pub(super) fn leg_title(
    contracts: f64,
    underlying: &str,
    right: OptionRight,
    strike: f64,
    expiry_day: i64,
) -> String {
    tr!(
        "{contracts} × {contract}",
        contracts = shares(contracts),
        contract = contract_parts(underlying, right, strike, expiry_day)
    )
}

/// The colour of an expiry: more than 45 days left is the theme's gain green, more than 21 amber,
/// and three weeks or fewer — an expired contract included — the theme's loss red. The same rule
/// colours the option cards' bar and the Expiries table's date.
pub(super) fn expiry_colour(days: i64) -> Color32 {
    if days > 45 {
        theme::UP
    } else if days > 21 {
        kit::ORANGE
    } else {
        theme::DOWN
    }
}

/// Where an option stands against the underlying's last price, in the language in use.
pub(super) fn moneyness_label(moneyness: Moneyness) -> &'static str {
    match moneyness {
        Moneyness::InTheMoney => tr!("In the money"),
        Moneyness::Near => tr!("Near the strike"),
        Moneyness::OutOfTheMoney => tr!("Out of the money"),
    }
}

/// Where an option stands against the underlying's last price, as a tone that follows the side of
/// the trade: a sold contract in the money is a loss waiting (red) and one out of it a gain (green),
/// and a bought contract reads the other way round. Near the strike, in the money or not, is amber
/// either way.
pub(super) fn moneyness_tone(moneyness: Moneyness, sold: bool) -> kit::Tone {
    match (moneyness, sold) {
        (Moneyness::InTheMoney, true) | (Moneyness::OutOfTheMoney, false) => kit::Tone::Bad,
        (Moneyness::Near, _) => kit::Tone::Warning,
        (Moneyness::OutOfTheMoney, true) | (Moneyness::InTheMoney, false) => kit::Tone::Good,
    }
}

/// The colour the theme gives an out-of-the-money option: the chart's own up green, which is what
/// the page uses for a gain and a positive figure.
pub(super) const OUT_OF_THE_MONEY: Color32 = theme::UP;

/// What covers an option sold, in the language in use. `currency` is the option's, which is the
/// currency the assignment's shortfall is counted in.
pub(super) fn coverage_label(coverage: Coverage, currency: &str) -> String {
    match coverage {
        Coverage::Shares { covered, contracts } => tr!(
            "covered {covered}/{contracts}",
            covered = shares(covered),
            contracts = shares(contracts)
        ),
        Coverage::Uncovered => tr!("uncovered").to_owned(),
        Coverage::CashSecured => tr!("cash secured").to_owned(),
        Coverage::CashShort { shortfall } => tr!(
            "cash short by {amount}",
            amount = format::amount(shortfall, currency)
        ),
        Coverage::CashUnknown => tr!("cash cover unknown").to_owned(),
    }
}

/// What the Expiries table calls the side of a contract, short enough for a column: the right and
/// the strike — `15 Call`.
pub(super) fn right_and_strike(right: OptionRight, strike: f64) -> String {
    let right = match right {
        OptionRight::Call => tr!("Call"),
        OptionRight::Put => tr!("Put"),
    };
    tr!(
        "{strike} {right}",
        strike = strike_text(strike),
        right = right
    )
}

#[cfg(test)]
mod tests {
    use super::{captured_percent, greek};

    #[test]
    fn a_captured_share_is_written_to_a_tenth_of_a_percent() {
        assert_eq!(captured_percent(0.824), "82.4%");
        assert_eq!(captured_percent(0.8), "80.0%");
        assert_eq!(captured_percent(0.0), "0.0%");
    }

    #[test]
    fn a_greek_is_written_to_its_places_without_a_negative_zero() {
        assert_eq!(greek(0.42, 2), "0.42");
        assert_eq!(greek(-0.0451, 3), "-0.045");
        assert_eq!(greek(0.375_240_3, 3), "0.375");
        assert_eq!(greek(-0.000_1, 3), "0.000");
        assert_eq!(greek(-0.0, 3), "0.000");
    }
}
