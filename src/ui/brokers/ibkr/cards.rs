//! The holdings as cards, one per underlying: the shares, the options still sold against them, the
//! options held long and the rows no underlying names. A card says what the statement carries —
//! quantity, cost, mark, value and the gain or loss at that mark — and never a price the statement
//! does not have.
//!
//! Cards are the page's default. The tables they replace are still there behind the toggle, with
//! their views and rules untouched.

use super::derive::{self, Badge, Card, CardId, Coverage, Leg, LongOption, Moneyness};
use super::option_fills::contract_parts;
use super::positions::{price, shares};
use crate::format;
use crate::i18n::tr;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, ParsedPositions, Position};
use eframe::egui::{self, Ui};

/// The usable width at which the cards get two columns.
const TWO_COLUMN_MIN_WIDTH: f32 = 900.0;
/// The gap between the two columns and between two cards above each other.
const CARD_GAP: f32 = 10.0;

/// Draws the cards that match `filter`, opening `detail` on the one whose Detail was clicked. The
/// order is the risk a person has to see first: a leg about to expire, then one in the money or
/// near its strike, then the heaviest group, then the ticker. A wide page lays them in two columns.
pub(super) fn draw(
    ui: &mut Ui,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    now_ms: i64,
    filter: &str,
    detail: &mut Option<CardId>,
) {
    let cards = derive::cards(report);
    let query = filter.trim().to_lowercase();
    let mut matching: Vec<(u8, &Card)> = cards
        .iter()
        .filter(|card| {
            query.is_empty()
                || card.ticker.to_lowercase().contains(&query)
                || card.description.to_lowercase().contains(&query)
        })
        .map(|card| (risk_rank(card, report, nav, now_ms), card))
        .collect();
    if matching.is_empty() {
        note(
            ui,
            tr!("No holding matches “{filter}”.", filter = filter.trim()),
        );
        return;
    }
    matching.sort_by(|(risk_a, a), (risk_b, b)| {
        risk_a
            .cmp(risk_b)
            .then_with(|| match (a.weight(nav), b.weight(nav)) {
                (Some(a), Some(b)) => b.total_cmp(&a),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.is_other().cmp(&b.is_other()))
            .then_with(|| a.ticker.to_uppercase().cmp(&b.ticker.to_uppercase()))
    });
    let matching: Vec<&Card> = matching.into_iter().map(|(_, card)| card).collect();

    if columns_for(ui.available_width()) == 2 {
        ui.columns(2, |columns| {
            for (index, holding) in matching.iter().enumerate() {
                let column = &mut columns[index % 2];
                if index >= 2 {
                    column.add_space(CARD_GAP);
                }
                card(column, holding, report, nav, now_ms, detail);
            }
        });
    } else {
        for (index, holding) in matching.iter().enumerate() {
            if index > 0 {
                ui.add_space(CARD_GAP);
            }
            card(ui, holding, report, nav, now_ms, detail);
        }
    }
}

/// The columns a page of `width` holds: two when there is room for a readable card each, one when
/// there is not.
fn columns_for(width: f32) -> usize {
    if width >= TWO_COLUMN_MIN_WIDTH { 2 } else { 1 }
}

/// How urgently a group asks to be looked at: a leg expiring within seven days first, then one the
/// statement's mark puts in the money or within 2% of its strike, then the quiet groups.
fn risk_rank(card: &Card, report: &ParsedPositions, nav: Option<&Nav>, now_ms: i64) -> u8 {
    let legs = derive::legs(card, report, nav, now_ms);
    if legs.iter().any(|leg| (0..=7).contains(&leg.days)) {
        return 0;
    }
    if legs
        .iter()
        .any(|leg| matches!(leg.moneyness, Some(Moneyness::InTheMoney | Moneyness::Near)))
    {
        return 1;
    }
    2
}

/// One card.
fn card(
    ui: &mut Ui,
    card: &Card,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    now_ms: i64,
    detail: &mut Option<CardId>,
) {
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        heading(ui, card, nav, detail);
        if card
            .stocks
            .iter()
            .any(|position| position.mark_price.is_none())
            && !card.stocks.is_empty()
        {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(kit::text(
                    tr!("This holding has no mark in the statement, so its P&L is left out."),
                    size::CAPTION + 0.5,
                    kit::REGULAR,
                    kit::ORANGE,
                ))
                .wrap(),
            );
        }
        figures(ui, card, nav);
        for leg in derive::legs(card, report, nav, now_ms) {
            ui.add_space(8.0);
            kit::divider(ui);
            ui.add_space(8.0);
            sold_leg(ui, &leg, now_ms);
        }
        for long in &card.long_options {
            ui.add_space(8.0);
            kit::divider(ui);
            ui.add_space(8.0);
            long_option(ui, long);
        }
        for other in &card.others {
            ui.add_space(8.0);
            kit::divider(ui);
            ui.add_space(8.0);
            other_holding(ui, other);
        }
    });
}

/// The ticker, what it is, the badge that says which way round it is, and the way into the detail.
fn heading(ui: &mut Ui, card: &Card, nav: Option<&Nav>, detail: &mut Option<CardId>) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(kit::text(
                &card.ticker,
                size::TITLE2 - 3.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            if !card.description.trim().is_empty() {
                ui.add(
                    egui::Label::new(kit::text(
                        &card.description,
                        size::CAPTION + 0.5,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ))
                    .wrap(),
                );
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if kit::push_button(ui, None, tr!("Detail"), true).clicked() {
                *detail = Some(card.id());
            }
            kit::value_chip(ui, badge_label(derive::badge(card, nav)), false);
        });
    });
}

/// What the card states above its options: the shares, what they cost, the statement's mark, what
/// they are worth there, and the gain or loss at that mark.
fn figures(ui: &mut Ui, card: &Card, nav: Option<&Nav>) {
    if card.is_other() {
        // The Other holdings card has no single quantity, cost or mark: its rows say their own.
        return;
    }
    let currency = card.currency();
    let mut any = false;
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 22.0;
        if !card.stocks.is_empty() {
            stat(
                ui,
                tr!("Shares"),
                &shares(card.shares()),
                theme::text_primary(),
            );
            any = true;
        }
        if let Some(basis) = card.cost_basis().zip(currency) {
            stat(
                ui,
                tr!("Cost basis"),
                &price(basis.0, basis.1),
                theme::text_primary(),
            );
            any = true;
        }
        if let Some(mark) = card.mark().zip(currency) {
            stat(
                ui,
                tr!("Statement mark"),
                &price(mark.0, mark.1),
                theme::text_primary(),
            );
            any = true;
        }
        if let Some(value) = card.value().zip(currency) {
            stat(
                ui,
                tr!("Value"),
                &format::amount(value.0, value.1),
                theme::text_primary(),
            );
            any = true;
        }
        if !card.stocks.is_empty() || currency.is_some() {
            let money = card.unrealized().zip(currency);
            let percent = card.unrealized_percent();
            let text = match (money, percent) {
                (Some(money), Some(percent)) => tr!(
                    "{amount} ({percent})",
                    amount = format::amount(money.0, money.1),
                    percent = signed_percent(percent)
                ),
                (Some(money), None) => format::amount(money.0, money.1),
                (None, _) => "—".to_owned(),
            };
            let colour = match card.unrealized() {
                Some(value) if value > 0.0 => theme::UP,
                Some(value) if value < 0.0 => theme::DOWN,
                _ => theme::text_primary(),
            };
            stat(ui, tr!("P&L at statement mark"), &text, colour);
            any = true;
        }
        if let Some(weight) = card.weight(nav) {
            stat(
                ui,
                tr!("Weight"),
                &derive::whole_percent(weight),
                theme::text_primary(),
            );
            any = true;
        }
    });
    if !any {
        note(
            ui,
            tr!("No shares are held; the contract is the whole card.").to_owned(),
        );
    }
}

/// One figure under its caption.
fn stat(ui: &mut Ui, label: &str, value: &str, colour: egui::Color32) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(kit::text(
            label,
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.label(kit::text(value, size::BODY, kit::SEMIBOLD, colour));
    });
}

/// One option the account still holds short: its contract, how it stands at the statement's mark,
/// what it was sold for, where it breaks even, how long it has and what covers it.
fn sold_leg(ui: &mut Ui, leg: &Leg, now_ms: i64) {
    let contract = contract_parts(
        &leg.option.underlying,
        leg.option.right,
        leg.option.strike,
        derive::expiry_day(&leg.option),
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            &contract,
            size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        if let Some(moneyness) = leg.moneyness {
            let tone = match moneyness {
                Moneyness::InTheMoney => kit::Tone::Bad,
                Moneyness::Near => kit::Tone::Warning,
                Moneyness::OutOfTheMoney => kit::Tone::Neutral,
            };
            kit::status_badge(ui, moneyness_label(moneyness), tone);
        }
        ui.label(kit::text(
            coverage_label(leg.coverage),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    });
    ui.add_space(2.0);
    let mut details: Vec<String> = vec![tr!(
        "{contracts} contracts",
        contracts = shares(leg.option.contracts)
    )];
    details.push(tr!(
        "sold at {premium}",
        premium = price(leg.option.premium, &leg.option.currency)
    ));
    details.push(tr!(
        "break-even {price}",
        price = price(leg.option.breakeven(), &leg.option.currency)
    ));
    details.push(derive::expiry_text(&leg.option, now_ms));
    ui.add(
        egui::Label::new(kit::text(
            details.join(" · "),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// An option held long, read from its symbol when it names one, and written raw when it does not.
fn long_option(ui: &mut Ui, long: &LongOption) {
    let title = match &long.contract {
        Some(contract) => contract_parts(
            &contract.underlying,
            contract.right,
            contract.strike,
            contract.expiry_day,
        ),
        None => long.position.symbol.trim().to_owned(),
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            title,
            size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.label(kit::text(
            tr!("Long"),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    });
    ui.add_space(2.0);
    let mut details: Vec<String> = vec![tr!(
        "{contracts} contracts",
        contracts = shares(long.position.quantity)
    )];
    if long.position.cost_basis_price != 0.0 {
        details.push(tr!(
            "cost {price}",
            price = price(long.position.cost_basis_price, &long.position.currency)
        ));
    }
    if let Some(mark) = long.position.mark_price {
        details.push(tr!(
            "mark {price}",
            price = price(mark, &long.position.currency)
        ));
    }
    if let (Some(mark), true) = (
        long.position.mark_price,
        long.position.cost_basis_price != 0.0,
    ) {
        let gain = (mark - long.position.cost_basis_price) * long.position.quantity;
        details.push(tr!(
            "P&L {amount}",
            amount = format::amount(gain, &long.position.currency)
        ));
    }
    ui.add(
        egui::Label::new(kit::text(
            details.join(" · "),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// A row that names no market this app reads, written as the statement wrote it.
fn other_holding(ui: &mut Ui, position: &Position) {
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            position.symbol.trim(),
            size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        if !position.description.trim().is_empty() {
            ui.label(kit::text(
                &position.description,
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        }
    });
    ui.add_space(2.0);
    let mut details: Vec<String> =
        vec![tr!("{quantity} held", quantity = shares(position.quantity))];
    if let Some(value) = position
        .position_value
        .or_else(|| position.mark_price.map(|mark| mark * position.quantity))
    {
        details.push(tr!(
            "value {amount}",
            amount = format::amount(value, &position.currency)
        ));
    }
    ui.add(
        egui::Label::new(kit::text(
            details.join(" · "),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// A comment under the figures, in the secondary colour.
fn note(ui: &mut Ui, text: String) {
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(kit::text(
            text,
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// The card's badge in the language in use.
pub(super) fn badge_label(badge: Badge) -> &'static str {
    match badge {
        Badge::Shares => tr!("Shares"),
        Badge::CoveredCalls => tr!("Covered calls"),
        Badge::ShortCalls => tr!("Short calls"),
        Badge::CashSecuredPuts => tr!("Cash-secured puts"),
        Badge::ShortPuts => tr!("Short puts"),
        Badge::LongOptions => tr!("Long options"),
        Badge::Mixed => tr!("Mixed"),
        Badge::ShortShares => tr!("Short shares"),
        Badge::Other => tr!("Other"),
    }
}

/// Where an option stands against the statement's mark, in the language in use.
pub(super) fn moneyness_label(moneyness: Moneyness) -> &'static str {
    match moneyness {
        Moneyness::InTheMoney => tr!("In the money"),
        Moneyness::Near => tr!("Near the strike"),
        Moneyness::OutOfTheMoney => tr!("Out of the money"),
    }
}

/// What covers an option sold, in the language in use.
pub(super) fn coverage_label(coverage: Coverage) -> String {
    match coverage {
        Coverage::Shares { covered, contracts } => tr!(
            "covered {covered}/{contracts}",
            covered = shares(covered),
            contracts = shares(contracts)
        ),
        Coverage::Uncovered => tr!("uncovered").to_owned(),
        Coverage::CashSecured => tr!("cash secured").to_owned(),
        Coverage::CashUnknown => tr!("cash cover unknown").to_owned(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;
    use eframe::egui::vec2;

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

    fn call(underlying: &str, strike: f64, contracts: f64, expiry: i64) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115C{:08.0}", strike * 1000.0),
            conid: None,
            right: OptionRight::Call,
            strike,
            expiry_ms: at(expiry),
            contracts,
            premium: 6.5,
            currency: "USD".to_owned(),
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.47)),
                stock("SOFI", 100.0, 9.0, Some(15.28)),
            ],
            options: vec![call("NU", 18.0, 3.0, 20), call("SOFI", 15.0, 1.0, 10)],
            ..ParsedPositions::default()
        }
    }

    fn draw(
        screen: &mut Screen,
        report: &ParsedPositions,
        nav: Option<&Nav>,
        detail: &mut Option<CardId>,
    ) -> eframe::egui::FullOutput {
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                super::draw(ui, report, nav, at(0), "", detail);
            });
        })
    }

    fn nav() -> Nav {
        Nav {
            account: "U1234567".to_owned(),
            currency: "USD".to_owned(),
            total: 100_000.0,
            cash: Some(40_000.0),
            stocks: None,
            options: None,
            bonds: None,
            report_date: None,
        }
    }

    #[test]
    fn a_card_states_the_holding_and_its_contract() {
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let mut detail = None;
        let words = Screen::words(&draw(&mut screen, &report(), None, &mut detail));
        for expected in [
            "NU",
            "300",
            "$12.00",
            "$13.47",
            "$4,041.00",
            "$441.00 (+12.3%)",
            "Covered calls",
            "NU 18 Call · Jan 21, 2027",
            "3 contracts · sold at $6.50 · break-even $24.50 · in 20 days",
            "covered 3/3",
            "Detail",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on a card: {words:?}"
            );
        }
    }

    /// A small group with an option about to expire comes before a larger quiet one, even though
    /// the quiet group is heavier.
    #[test]
    fn the_riskier_card_comes_before_a_larger_quiet_one() {
        let report = ParsedPositions {
            positions: vec![
                stock("SOFI", 1_000.0, 20.0, Some(20.0)),
                stock("NU", 100.0, 12.0, Some(19.0)),
            ],
            options: vec![call("NU", 18.0, 1.0, 3)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(800.0, 900.0));
        let mut detail = None;
        let words = Screen::words(&draw(&mut screen, &report, Some(&nav()), &mut detail));
        let at = |ticker: &str| {
            words
                .iter()
                .position(|word| word == ticker)
                .unwrap_or_else(|| panic!("{ticker} is not on a card: {words:?}"))
        };
        assert!(
            at("NU") < at("SOFI"),
            "the expiring NU card comes first: {words:?}"
        );
    }

    #[test]
    fn the_cards_use_two_columns_only_when_the_page_is_wide() {
        assert_eq!(columns_for(320.0), 1);
        assert_eq!(columns_for(899.0), 1);
        assert_eq!(columns_for(900.0), 2);
        assert_eq!(columns_for(1088.0), 2);
    }

    /// A wide page puts the filtered cards in two columns, in the same risk-first order.
    #[test]
    fn a_wide_page_lays_the_cards_in_two_columns() {
        let report = ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.47)),
                stock("SOFI", 100.0, 9.0, Some(15.28)),
            ],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 700.0));
        let mut detail = None;
        let output = draw(&mut screen, &report, None, &mut detail);
        let nu = Screen::position_of(&output, "NU").expect("NU");
        let sofi = Screen::position_of(&output, "SOFI").expect("SOFI");
        assert!(
            (nu.y - sofi.y).abs() < 2.0,
            "the two cards start on one row: {nu:?}, {sofi:?}"
        );
        assert!(
            sofi.x > nu.x + 200.0,
            "the second card is in the right column: {nu:?}, {sofi:?}"
        );
    }

    /// No mark is no P&L and no moneyness: the card says so rather than invent one.
    #[test]
    fn a_holding_without_a_mark_says_its_pnl_is_left_out() {
        let report = ParsedPositions {
            positions: vec![stock("PATH", 250.0, 18.4, None)],
            options: vec![call("PATH", 18.0, 1.0, 20)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 560.0));
        let mut detail = None;
        let words = Screen::words(&draw(&mut screen, &report, None, &mut detail));
        assert!(
            words
                .iter()
                .any(|word| word.contains("no mark in the statement")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "P&L at statement mark"),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "In the money"),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Near the strike"),
            "{words:?}"
        );
    }

    /// The filter narrows the cards, and one that matches nothing says so.
    #[test]
    fn the_filter_narrows_the_cards() {
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let mut detail = None;
        let report = report();
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                super::draw(ui, &report, None, at(0), "nu", &mut detail);
            });
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "NU"), "{words:?}");
        assert!(!words.iter().any(|word| word == "SOFI"), "{words:?}");

        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                super::draw(ui, &report, None, at(0), "zzz", &mut detail);
            });
        });
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word.contains("No holding matches")),
            "{words:?}"
        );
    }

    #[test]
    fn a_signed_percentage_keeps_its_sign_and_one_decimal() {
        assert_eq!(signed_percent(12.24), "+12.2%");
        assert_eq!(signed_percent(-3.0), "-3.0%");
        assert_eq!(signed_percent(0.0), "0.0%");
        assert_eq!(signed_percent(-0.0), "0.0%");
    }

    #[test]
    fn the_labels_read_the_way_the_statement_does() {
        assert_eq!(badge_label(Badge::CoveredCalls), tr!("Covered calls"));
        assert_eq!(moneyness_label(Moneyness::InTheMoney), tr!("In the money"));
        assert_eq!(
            coverage_label(Coverage::CashUnknown),
            tr!("cash cover unknown")
        );
    }
}
