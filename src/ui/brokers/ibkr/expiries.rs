//! The open options the account sold that expire within 30 days, as a compact table. It is only
//! drawn when the statement holds one: a statement of shares alone has no Expiries section at all.
//!
//! The range picks the week ahead or the whole 30 days. Each row says the day, the contract, the
//! contracts sold, where the shares stand against the strike, the premium, and what covers it.
//! A contract already closed is not here; it belongs to Recent activity.

use super::derive::{self, Moneyness};
use super::text::{
    coverage_label, expiry_colour, moneyness_label, price, right_and_strike, shares,
};
use crate::i18n::tr;
use crate::ui::kit::table::{self, col};
use crate::ui::kit::time_text::date_text;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::ParsedPositions;
use eframe::egui::{self, Ui};

/// How far ahead the table looks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Range {
    Week,
    #[default]
    Month,
}

impl Range {
    /// The last day the range holds.
    fn limit(self) -> i64 {
        match self {
            Self::Week => 7,
            Self::Month => 30,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Week => tr!("This week"),
            Self::Month => tr!("Next 30 days"),
        }
    }
}

/// The section, when the statement holds an open option expiring within 30 days. `true` when it
/// drew anything.
pub(super) fn section(
    ui: &mut Ui,
    report: &ParsedPositions,
    cash: derive::CashContext,
    now_ms: i64,
    market: &derive::MarketPrices,
    range: &mut Range,
) -> bool {
    // The table shows no greeks, so it reads the legs without any chain's volatility.
    let legs = derive::option_legs(
        report,
        cash,
        now_ms,
        &std::collections::HashMap::new(),
        market,
    );
    let within_month: Vec<&derive::OptionLeg> = legs
        .iter()
        .filter(|leg| leg.is_sold() && (0..=30).contains(&leg.days))
        .collect();
    if within_month.is_empty() {
        return false;
    }
    let rows: Vec<&derive::OptionLeg> = within_month
        .into_iter()
        .filter(|leg| leg.days <= range.limit())
        .collect();

    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Expiries"),
            15.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            kit::segmented(
                ui,
                ui.scope_id().with("ibkr-expiry-range"),
                &[
                    (Range::Week, Range::Week.label()),
                    (Range::Month, Range::Month.label()),
                ],
                range,
            );
        });
    });
    ui.add_space(4.0);
    ui.label(kit::text(
        tr!("Open sold options expiring within 30 days, soonest first."),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    ui.add_space(8.0);
    if rows.is_empty() {
        ui.label(kit::text(
            tr!("No option expires in this range."),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        return true;
    }

    table(ui, &rows);
    if rows
        .iter()
        .any(|leg| leg.underlying_source == Some(derive::PriceSource::Statement))
    {
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(kit::text(
                tr!("An underlying price taken from the statement is stale."),
                size::CAPTION + 0.5,
                kit::REGULAR,
                kit::ORANGE,
            ))
            .wrap(),
        );
    }
    true
}

/// The table itself: the day, the symbol, the right and strike, contracts, where the shares stood,
/// the premium and what covers the leg.
fn table(ui: &mut Ui, rows: &[&derive::OptionLeg]) {
    let dates: Vec<String> = rows.iter().map(|leg| date_text(leg.expiry_ms())).collect();
    let symbols: Vec<&str> = rows.iter().map(|leg| leg.underlying.as_str()).collect();
    let strikes: Vec<String> = rows
        .iter()
        .map(|leg| right_and_strike(leg.contract.right, leg.contract.strike))
        .collect();
    let contracts: Vec<String> = rows.iter().map(|leg| shares(leg.contracts)).collect();
    let moneyness: Vec<&str> = rows
        .iter()
        .map(|leg| leg.moneyness.map_or("—", moneyness_label))
        .collect();
    let premiums: Vec<String> = rows
        .iter()
        .map(|leg| price(leg.basis, &leg.currency))
        .collect();
    let coverages: Vec<String> = rows
        .iter()
        .map(|leg| {
            leg.coverage.map_or_else(
                || "—".to_owned(),
                |coverage| coverage_label(coverage, &leg.currency),
            )
        })
        .collect();

    let date = table::texts_width(ui, 92.0, dates.iter().map(String::as_str));
    let symbol = table::texts_width(ui, 64.0, symbols.iter().copied());
    let strike = table::texts_width(ui, 90.0, strikes.iter().map(String::as_str));
    let contracts_width = table::texts_width(ui, 74.0, contracts.iter().map(String::as_str));
    let money = table::badges_width(ui, 88.0, moneyness.iter().copied());
    let premium = table::texts_width(ui, 78.0, premiums.iter().map(String::as_str));
    let coverage = table::texts_width(ui, 116.0, coverages.iter().map(String::as_str));
    let columns = [
        col(tr!("Date"), date, 0.4, false),
        col(tr!("Symbol"), symbol, 0.4, false),
        col(tr!("Right and strike"), strike, 0.6, false),
        col(tr!("Contracts"), contracts_width, 0.4, true),
        col(tr!("Moneyness"), money, 0.5, false),
        col(tr!("Premium"), premium, 0.4, true),
        col(tr!("Coverage"), coverage, 0.7, false),
    ];
    table::show_rows(
        ui,
        "ibkr-expiries",
        &columns,
        rows.len(),
        |ui, row, column| {
            let leg = rows[row];
            match column {
                0 => table::figure(ui, &dates[row], expiry_colour(leg.days)),
                1 => table::text_cell(ui, symbols[row], theme::text_primary()),
                2 => table::text_cell(ui, &strikes[row], theme::text_primary()),
                3 => table::figure(ui, &contracts[row], theme::text_primary()),
                4 => match leg.moneyness {
                    Some(Moneyness::InTheMoney) => table::tag(ui, moneyness[row], theme::down()),
                    Some(Moneyness::Near) => table::tag(ui, moneyness[row], kit::ORANGE),
                    Some(Moneyness::OutOfTheMoney) => {
                        table::tag(ui, moneyness[row], super::text::out_of_the_money())
                    }
                    None => table::figure(ui, moneyness[row], theme::text_tertiary()),
                },
                5 => table::figure(ui, &premiums[row], theme::text_primary()),
                _ => table::text_cell(ui, &coverages[row], theme::text_secondary()),
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;
    use eframe::egui::vec2;

    fn at(days: i64) -> i64 {
        session::local_instant(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
    }

    fn stock(symbol: &str, quantity: f64, mark: f64) -> Position {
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
            cost_basis_price: mark,
            cost_basis_money: Some(mark * quantity),
            mark_price: Some(mark),
            position_value: Some(mark * quantity),
            report_date: None,
        }
    }

    fn call(underlying: &str, strike: f64, contracts: f64, days: i64) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115C{:08.0}", strike * 1000.0),
            conid: None,
            right: OptionRight::Call,
            strike,
            expiry_ms: at(days),
            contracts,
            premium: 6.5,
            currency: "USD".to_owned(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![stock("NU", 300.0, 16.0), stock("SOFI", 100.0, 14.0)],
            options: vec![call("NU", 15.0, 3.0, 5), call("SOFI", 15.0, 1.0, 20)],
            ..ParsedPositions::default()
        }
    }

    fn draw(
        screen: &mut Screen,
        report: &ParsedPositions,
        range: &mut Range,
    ) -> eframe::egui::FullOutput {
        let now = at(0);
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                section(
                    ui,
                    report,
                    derive::CashContext::default(),
                    now,
                    &derive::MarketPrices::default(),
                    range,
                );
            });
        })
    }

    /// The table is drawn only when an option expires within 30 days, and each range holds its own
    /// options: the week, then the 30 days.
    #[test]
    fn the_expiries_hold_their_range_and_leave_closed_contracts_out() {
        let report = report();
        let mut screen = Screen::new(vec2(1200.0, 420.0));
        let mut week = Range::Week;
        let words = Screen::words(&draw(&mut screen, &report, &mut week));
        for expected in ["Expiries", "NU", "15 Call", "In the money", "covered 3/3"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not in the week's table: {words:?}"
            );
        }
        assert!(!words.iter().any(|word| word == "SOFI"), "{words:?}");

        let mut month = Range::Month;
        let words = Screen::words(&draw(&mut screen, &report, &mut month));
        assert!(words.iter().any(|word| word == "SOFI"), "{words:?}");
    }

    #[test]
    fn a_statement_with_no_option_expiring_draws_no_section() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 16.0)],
            options: vec![call("NU", 15.0, 1.0, 40)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 420.0));
        let mut range = Range::Month;
        let output = draw(&mut screen, &report, &mut range);
        assert!(
            Screen::words(&output).is_empty(),
            "{:?}",
            Screen::words(&output)
        );
    }

    #[test]
    fn a_range_with_nothing_in_it_says_so() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 16.0)],
            options: vec![call("NU", 15.0, 1.0, 20)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 420.0));
        let mut week = Range::Week;
        let words = Screen::words(&draw(&mut screen, &report, &mut week));
        assert!(
            words
                .iter()
                .any(|word| word == "No option expires in this range."),
            "{words:?}"
        );
    }
}
