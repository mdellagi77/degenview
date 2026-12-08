//! The holdings as two dashboards: the shares, one card per stock holding, and the options, one
//! card per leg. A card says what the statement carries — quantity, cost, last price, value, the
//! gain or loss at that price and what covers an option sold — and never a price the statement does
//! not have. The risk a person has to see first comes first: an option about to expire, one in the
//! money or near its strike, a sold put whose assignment the cash does not cover; a share group a
//! quarter of the account or more.
//!
//! No card mixes shares with options, and the two dashboards lay out independently in two columns
//! once the page is wide enough for a readable card each.

use super::bar;
use super::derive::{self, CashContext, Coverage, Moneyness, OptionLeg, ShareCard};
use super::text::{self, contract_parts, money, price, shares, signed_percent, whole_percent};
use crate::format;
use crate::i18n::{join_list, tr, tr_n};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, ParsedPositions};
use eframe::egui::{self, Ui};

/// The usable width at which the cards get two columns.
const TWO_COLUMN_MIN_WIDTH: f32 = 900.0;
/// The gap between the two columns and between two cards above each other.
const CARD_GAP: f32 = 10.0;

/// The shares dashboard: one card per stock holding, risk-first.
pub(super) fn shares_section(
    ui: &mut Ui,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    filter: &str,
) {
    let cards = derive::share_cards(report);
    if cards.is_empty() {
        return;
    }
    crate::ui::settings::card::section_title(
        ui,
        tr!("Shares"),
        Some(tr!("One card per stock holding, shares only.")),
    );
    let query = filter.trim().to_lowercase();
    let mut matching: Vec<&ShareCard> = cards
        .iter()
        .filter(|card| {
            query.is_empty()
                || card.ticker.to_lowercase().contains(&query)
                || card.description.to_lowercase().contains(&query)
        })
        .collect();
    if matching.is_empty() {
        note(
            ui,
            tr!("No share matches “{filter}”.", filter = filter.trim()),
        );
        return;
    }
    matching.sort_by(|a, b| {
        share_rank(a, nav)
            .cmp(&share_rank(b, nav))
            .then_with(|| match (a.weight(nav), b.weight(nav)) {
                (Some(a), Some(b)) => b.total_cmp(&a),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.ticker.to_uppercase().cmp(&b.ticker.to_uppercase()))
    });
    layout(ui, &matching, |ui, card| {
        share_card(ui, card, nav);
    });
}

/// The options dashboard: the top-level heading, then the contracts the account sold and the ones it
/// bought as two labelled groups, each riskier first. Options never share a card with the shares
/// under them, and a card is on one side or the other.
pub(super) fn options_section(
    ui: &mut Ui,
    report: &ParsedPositions,
    cash: CashContext,
    now_ms: i64,
    live_marks: &std::collections::HashMap<String, f64>,
    filter: &str,
) {
    let legs = derive::option_legs(report, cash, now_ms, live_marks);
    if legs.is_empty() {
        return;
    }
    crate::ui::settings::card::section_title(
        ui,
        tr!("Options"),
        Some(tr!("One card per option leg, sold and bought apart.")),
    );
    let query = filter.trim().to_lowercase();
    let matching: Vec<&OptionLeg> = legs
        .iter()
        .filter(|leg| {
            query.is_empty()
                || leg.underlying.to_lowercase().contains(&query)
                || leg.description.to_lowercase().contains(&query)
        })
        .collect();
    if matching.is_empty() {
        note(
            ui,
            tr!("No option matches “{filter}”.", filter = filter.trim()),
        );
        return;
    }
    let mut sold: Vec<&OptionLeg> = matching
        .iter()
        .copied()
        .filter(|leg| leg.is_sold())
        .collect();
    let mut bought: Vec<&OptionLeg> = matching
        .iter()
        .copied()
        .filter(|leg| !leg.is_sold())
        .collect();
    let mut drew = false;
    if !sold.is_empty() {
        group_title(ui, tr!("Sold options"));
        sort_legs(&mut sold);
        layout(ui, &sold, |ui, leg| option_card(ui, leg, cash, now_ms));
        drew = true;
    }
    if !bought.is_empty() {
        if drew {
            ui.add_space(18.0);
        }
        group_title(ui, tr!("Bought options"));
        sort_legs(&mut bought);
        layout(ui, &bought, |ui, leg| option_card(ui, leg, cash, now_ms));
    }
    note(
        ui,
        tr!("In/out of the money uses the latest quote; the statement's mark is the fallback.")
            .to_owned(),
    );
}

/// A group's name under the dashboard's heading: which side of the options the cards below are.
fn group_title(ui: &mut Ui, title: &str) {
    ui.label(kit::text(
        title,
        size::BODY,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add_space(6.0);
}

/// The legs riskiest first: soonest expiry, then moneyness, then a sold put whose cash does not cover
/// it. Each group is ordered on its own.
fn sort_legs(legs: &mut [&OptionLeg]) {
    legs.sort_by(|a, b| {
        option_rank(a)
            .cmp(&option_rank(b))
            .then_with(|| a.expiry_ms().cmp(&b.expiry_ms()))
            .then_with(|| {
                a.underlying
                    .to_uppercase()
                    .cmp(&b.underlying.to_uppercase())
            })
            .then_with(|| a.contract.strike.total_cmp(&b.contract.strike))
    });
}

/// Draws `items` in two columns once the page is wide enough, one otherwise, keeping their order.
fn layout<T>(ui: &mut Ui, items: &[T], mut card: impl FnMut(&mut Ui, &T)) {
    if columns_for(ui.available_width()) == 2 {
        ui.columns(2, |columns| {
            for (index, item) in items.iter().enumerate() {
                let column = &mut columns[index % 2];
                if index >= 2 {
                    column.add_space(CARD_GAP);
                }
                card(column, item);
            }
        });
    } else {
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                ui.add_space(CARD_GAP);
            }
            card(ui, item);
        }
    }
}

/// The columns a page of `width` holds: two when there is room for a readable card each, one when
/// there is not.
fn columns_for(width: f32) -> usize {
    if width >= TWO_COLUMN_MIN_WIDTH { 2 } else { 1 }
}

/// How urgently a share group asks to be looked at: a group a quarter of the account or more first,
/// then one whose statement row has no last price, then the rest. The heavier group leads within a
/// rank.
fn share_rank(card: &ShareCard, nav: Option<&Nav>) -> u8 {
    if card.is_heavy(nav) {
        return 0;
    }
    if !card.has_last_price() {
        return 1;
    }
    2
}

/// How urgently an option leg asks to be looked at: one expiring within seven days first, then one
/// in the money, then one within 2% of its strike, then a sold put whose assignment the cash does
/// not cover, then the rest. Expiry breaks a tie, then the ticker.
fn option_rank(leg: &OptionLeg) -> u8 {
    if leg.expires_within_week() {
        return 0;
    }
    match leg.moneyness {
        Some(Moneyness::InTheMoney) => 1,
        Some(Moneyness::Near) => 2,
        _ if leg.coverage.is_some_and(Coverage::is_short) => 3,
        _ => 4,
    }
}

/// One underlying's shares.
fn share_card(ui: &mut Ui, card: &ShareCard, nav: Option<&Nav>) {
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        heading(ui, card);
        states(ui, card, nav);
        figures(ui, card, nav);
    });
}

/// The ticker and what it is.
fn heading(ui: &mut Ui, card: &ShareCard) {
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
}

/// What a person has to see about the shares before the figures: a group that is most of the
/// account, and a statement row with no last price to value it at.
fn states(ui: &mut Ui, card: &ShareCard, nav: Option<&Nav>) {
    let mut wrote = false;
    if let Some(weight) = card.weight(nav).filter(|weight| *weight >= 0.25) {
        note_colour(
            ui,
            tr!("{percent} of the account", percent = whole_percent(weight)),
            kit::ORANGE,
        );
        wrote = true;
    }
    if !card.has_last_price() {
        note_colour(
            ui,
            tr!("No last price in the statement, so its P&L is left out.").to_owned(),
            kit::ORANGE,
        );
        wrote = true;
    }
    if wrote {
        ui.add_space(2.0);
    }
}

/// The shares' figures: what is held, what it cost, the statement's last price, what they are worth
/// there, the gain or loss at that price, and the group's weight.
fn figures(ui: &mut Ui, card: &ShareCard, nav: Option<&Nav>) {
    let currency = card.currency();
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 22.0;
        stat(
            ui,
            tr!("Shares"),
            &shares(card.shares()),
            theme::text_primary(),
        );
        if let Some(basis) = card.cost_basis().zip(currency) {
            stat(
                ui,
                tr!("Cost basis"),
                &price(basis.0, basis.1),
                theme::text_primary(),
            );
        }
        if let Some(last) = card.last_price().zip(currency) {
            stat(
                ui,
                tr!("Last price"),
                &price(last.0, last.1),
                theme::text_primary(),
            );
        } else {
            stat(ui, tr!("Last price"), "—", theme::text_tertiary());
        }
        if let Some(value) = card.value().zip(currency) {
            stat(
                ui,
                tr!("Value"),
                &format::amount(value.0, value.1),
                theme::text_primary(),
            );
        }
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
        stat(ui, tr!("P&L at last price"), &text, colour);
        if let Some(weight) = card.weight(nav) {
            stat(
                ui,
                tr!("Weight"),
                &whole_percent(weight),
                theme::text_primary(),
            );
        }
    });
}

/// One option leg: what it is, how it stands against the underlying, the premium or cost, the
/// statement's last price, the gain or loss there, how long it has and what covers it.
fn option_card(ui: &mut Ui, leg: &OptionLeg, cash: CashContext, now_ms: i64) {
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let title = contract_parts(
            &leg.underlying,
            leg.contract.right,
            leg.contract.strike,
            leg.expiry_day(),
        );
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add(
                    egui::Label::new(kit::text(
                        &title,
                        size::BODY + 1.0,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ))
                    .wrap(),
                );
                if !leg.description.trim().is_empty() {
                    ui.add(
                        egui::Label::new(kit::text(
                            &leg.description,
                            size::CAPTION + 0.5,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ))
                        .wrap(),
                    );
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                moneyness(ui, leg);
                ui.label(kit::text(
                    text::leg_side(leg.is_sold()),
                    size::CAPTION + 0.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
        });
        if let Some(amount) = leg.intrinsic {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(kit::text(
                    tr!("ITM by {amount}", amount = money(amount, &leg.currency)),
                    size::CAPTION + 0.5,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                if leg.underlying_is_quote {
                    ui.label(kit::text(
                        tr!("· quote"),
                        size::CAPTION + 0.5,
                        kit::REGULAR,
                        theme::text_tertiary(),
                    ));
                }
            });
        }
        option_figures(ui, leg);
        expiry(ui, leg, now_ms);
        assignment(ui, leg, cash);
        if leg.last_price.is_none() {
            note_colour(
                ui,
                tr!("No last price in the statement, so its P&L is left out.").to_owned(),
                kit::ORANGE,
            );
        }
        ui.add_space(2.0);
    });
}

/// The moneyness badge: red in the money, amber near the strike, green out of it. No underlying price
/// at all is a neutral badge rather than nothing, so a card never hides what it cannot read.
fn moneyness(ui: &mut Ui, leg: &OptionLeg) {
    match leg.moneyness {
        Some(moneyness) => kit::status_badge(
            ui,
            text::moneyness_label(moneyness),
            text::moneyness_tone(moneyness),
        ),
        None => kit::status_badge(ui, tr!("No price"), kit::Tone::Neutral),
    };
}

/// The leg's figures: the contracts, what they were sold for or cost, where they break even, the
/// statement's last price and the gain or loss at it.
fn option_figures(ui: &mut Ui, leg: &OptionLeg) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 22.0;
        stat(
            ui,
            tr!("Contracts"),
            &shares(leg.contracts),
            theme::text_primary(),
        );
        stat(
            ui,
            if leg.is_sold() {
                tr!("Sold at")
            } else {
                tr!("Cost basis")
            },
            &price(leg.basis, &leg.currency),
            theme::text_primary(),
        );
        if let Some(option) = &leg.sold {
            stat(
                ui,
                tr!("Break-even"),
                &price(option.breakeven(), &leg.currency),
                theme::text_primary(),
            );
        }
        match leg.last_price {
            Some(last) => stat(
                ui,
                tr!("Last price"),
                &price(last, &leg.currency),
                theme::text_primary(),
            ),
            None => stat(ui, tr!("Last price"), "—", theme::text_tertiary()),
        }
        let text = leg
            .pnl
            .map_or_else(|| "—".to_owned(), |value| money(value, &leg.currency));
        let colour = match leg.pnl {
            Some(value) if value > 0.0 => theme::UP,
            Some(value) if value < 0.0 => theme::DOWN,
            _ => theme::text_primary(),
        };
        stat(ui, tr!("P&L at last price"), &text, colour);
    });
}

/// How far through its life the contract is, as a labelled bar: green with more than 45 days left,
/// amber down to three weeks, red once it has expired.
fn expiry(ui: &mut Ui, leg: &OptionLeg, now_ms: i64) {
    ui.add_space(8.0);
    let colour = text::expiry_colour(leg.days);
    ui.label(kit::text(
        leg.expiry_label(),
        size::CAPTION + 0.5,
        kit::REGULAR,
        colour,
    ));
    ui.add_space(3.0);
    bar::progress(ui, leg.expiry_progress(now_ms), colour);
}

/// The cash a sold put's assignment would take, as a labelled bar against the account's cash. A put
/// whose conversion or cash the statement cannot show keeps the plain line and no bar.
fn assignment(ui: &mut Ui, leg: &OptionLeg, cash: CashContext) {
    if let Some(assignment) = leg.assignment {
        let coverage = leg.coverage.unwrap_or(Coverage::CashUnknown);
        let Some(need) = leg.assignment_base else {
            note_colour(
                ui,
                tr!(
                    "Assignment cash {amount} · {cover}",
                    amount = money(assignment, &leg.currency),
                    cover = text::coverage_label(coverage, &leg.currency)
                ),
                kit::ORANGE,
            );
            return;
        };
        let Some(available) = cash.nav.and_then(|nav| nav.cash) else {
            note_colour(
                ui,
                tr!(
                    "Assignment cash {amount} · {cover}",
                    amount = money(assignment, &leg.currency),
                    cover = text::coverage_label(coverage, &leg.currency)
                ),
                kit::ORANGE,
            );
            return;
        };
        let currency = cash
            .nav
            .map_or(leg.currency.as_str(), |nav| nav.currency.as_str());
        let fraction = derive::assignment_fraction(need, available);
        let colour = assignment_colour(coverage);
        let line = assignment_label(
            need,
            available,
            coverage,
            currency,
            fraction,
            leg.assignment_converted,
        );
        note_colour(ui, line, colour);
        ui.add_space(3.0);
        bar::progress(ui, fraction, colour);
    } else if leg.is_sold() {
        if let Some(coverage) = leg.coverage {
            note_colour(
                ui,
                text::coverage_label(coverage, &leg.currency),
                if coverage.is_full() {
                    theme::text_secondary()
                } else {
                    kit::ORANGE
                },
            );
        }
    }
}

/// The cash bar's colour: the theme's gain green when the cash covers it, amber when it does not.
fn assignment_colour(coverage: Coverage) -> egui::Color32 {
    if coverage.is_full() {
        theme::UP
    } else {
        kit::ORANGE
    }
}

/// The cash bar's label, in the account's currency: what the assignment needs of the cash, its share
/// of it, and — when there is not enough — the shortfall. `converted` says the need was translated
/// from the option's own currency.
fn assignment_label(
    need: f64,
    available: f64,
    coverage: Coverage,
    currency: &str,
    fraction: f64,
    converted: bool,
) -> String {
    let need = money(need, currency);
    let available = money(available, currency);
    let percent = whole_percent(fraction);
    match (coverage, converted) {
        (Coverage::CashShort { shortfall }, false) => tr!(
            "Assignment {need} of {available} cash · short {shortfall}",
            need = need,
            available = available,
            shortfall = money(shortfall, currency)
        ),
        (Coverage::CashShort { shortfall }, true) => tr!(
            "Assignment {need} of {available} cash · short {shortfall} · converted",
            need = need,
            available = available,
            shortfall = money(shortfall, currency)
        ),
        (_, false) => tr!(
            "Assignment {need} of {available} cash · {percent}",
            need = need,
            available = available,
            percent = percent
        ),
        (_, true) => tr!(
            "Assignment {need} of {available} cash · {percent} · converted",
            need = need,
            available = available,
            percent = percent
        ),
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

/// A line under the figures, in the colour that says whether it is a state or a note.
fn note_colour(ui: &mut Ui, text: String, colour: egui::Color32) {
    ui.add_space(5.0);
    ui.add(egui::Label::new(kit::text(text, size::CAPTION + 0.5, kit::REGULAR, colour)).wrap());
}

/// A comment under a dashboard, in the secondary colour.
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

/// What a statement with no shares and no option legs says instead of the dashboards, naming which
/// section to ask for rather than reading as an empty account. A query set up for another section
/// is the usual one.
pub(super) fn empty(ui: &mut Ui, report: &ParsedPositions) {
    let (title, detail) = no_rows(report);
    ui.label(kit::text(
        title,
        size::BODY,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(kit::text(
            detail,
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// The title and the detail of [`empty`], in the language in use.
fn no_rows(report: &ParsedPositions) -> (String, String) {
    if report.unreadable > 0 {
        return (
            tr!("The statement's rows could not be read").to_owned(),
            tr_n!(
                report.unreadable,
                "{count} row came without the header that names its columns, so no holding could be \
                 matched to it.",
                "{count} rows came without the header that names their columns, so no holding could \
                 be matched to them."
            ),
        );
    }
    if !report.skipped.is_empty() {
        return (
            tr!("No holdings in the statement").to_owned(),
            tr!("The rows it carried are listed below, each with the reason it has no chart.")
                .to_owned(),
        );
    }
    if report.has_positions_section() {
        return (
            tr!("The statement holds no open positions").to_owned(),
            tr!(
                "Its Open Positions section has no rows: the account held nothing on the \
                 statement's report date."
            )
            .to_owned(),
        );
    }
    let carried: Vec<&str> = report.section_names().collect();
    (
        tr!("The statement has no Open Positions section").to_owned(),
        if carried.is_empty() {
            tr!(
                "The query carries no section this app reads. Ask for an Open Positions section, \
                 in the CSV format, on IBKR's site, then refresh."
            )
            .to_owned()
        } else {
            tr!(
                "The query carries {sections}. Ask for an Open Positions section, in the CSV \
                 format, on IBKR's site, then refresh.",
                sections = join_list(&carried)
            )
            .to_owned()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{
        AssetCategory, OptionRight, Position, SkipReason, Skipped, SoldOption,
    };
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;
    use eframe::egui::vec2;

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

    fn call(
        underlying: &str,
        strike: f64,
        contracts: f64,
        premium: f64,
        expiry: i64,
        mark: Option<f64>,
    ) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115C{:08.0}", strike * 1000.0),
            conid: None,
            right: OptionRight::Call,
            strike,
            expiry_ms: at(expiry),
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

    fn put(underlying: &str, strike: f64, contracts: f64, expiry: i64) -> SoldOption {
        let mut option = call(underlying, strike, contracts, 1.0, expiry, None);
        option.right = OptionRight::Put;
        option.symbol = format!("{underlying:<6}270115P{:08.0}", strike * 1000.0);
        option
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

    fn draw_shares(
        screen: &mut Screen,
        report: &ParsedPositions,
        nav: Option<&Nav>,
    ) -> eframe::egui::FullOutput {
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(ui, report, nav, "");
            });
        })
    }

    fn draw_options(
        screen: &mut Screen,
        report: &ParsedPositions,
        nav: Option<&Nav>,
    ) -> eframe::egui::FullOutput {
        draw_options_with_marks(screen, report, nav, &std::collections::HashMap::new())
    }

    fn draw_options_with_marks(
        screen: &mut Screen,
        report: &ParsedPositions,
        nav: Option<&Nav>,
        live_marks: &std::collections::HashMap<String, f64>,
    ) -> eframe::egui::FullOutput {
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    report,
                    CashContext::new(nav, None),
                    at(0),
                    live_marks,
                    "",
                );
            });
        })
    }

    #[test]
    fn a_share_card_states_the_holding_and_its_figures() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.47))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_shares(&mut screen, &report, None));
        for expected in [
            "NU",
            "Shares",
            "300",
            "$12.00",
            "Last price",
            "$13.47",
            "$4,041.00",
            "$441.00 (+12.3%)",
            "P&L at last price",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on a share card: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "In the money"),
            "a share card is not an option card: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Detail"),
            "a share card has no detail button: {words:?}"
        );
    }

    /// The two dashboards never mix: a share and the contract sold against it are two cards, and
    /// neither has a Detail button.
    #[test]
    fn shares_and_options_are_drawn_as_separate_dashboards() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(19.0))],
            options: vec![call("NU", 18.0, 3.0, 6.5, 20, Some(4.1))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let share_words = Screen::words(&draw_shares(&mut screen, &report, None));
        assert!(
            !share_words.iter().any(|word| word == "Detail"),
            "a share card has no detail button: {share_words:?}"
        );
        assert!(
            !share_words.iter().any(|word| word.contains("Call ·")),
            "the share card carries no contract: {share_words:?}"
        );

        let option_words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            option_words
                .iter()
                .any(|word| word == "NU 18 Call · Jan 21, 2027"),
            "{option_words:?}"
        );
        assert!(
            !option_words.iter().any(|word| word == "Detail"),
            "an option card has no detail sheet: {option_words:?}"
        );
    }

    /// The option about to expire comes before the one with weeks left, whatever order the
    /// statement wrote them in.
    #[test]
    fn the_option_about_to_expire_comes_first() {
        let report = ParsedPositions {
            options: vec![
                call("SOFI", 15.0, 1.0, 1.0, 20, None),
                call("NU", 18.0, 1.0, 1.0, 3, None),
            ],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(800.0, 1200.0));
        let output = draw_options(&mut screen, &report, None);
        let nu = Screen::position_of(&output, "NU 18 Call · Jan 4, 2027").expect("NU");
        let sofi = Screen::position_of(&output, "SOFI 15 Call · Jan 21, 2027").expect("SOFI");
        assert!(
            (nu.y, nu.x) < (sofi.y, sofi.x),
            "the expiring NU leg leads: {nu:?}, {sofi:?}"
        );
    }

    /// A group that is a quarter of the account leads the shares and says why.
    #[test]
    fn a_heavy_share_group_leads_and_states_its_weight() {
        let report = ParsedPositions {
            positions: vec![
                stock("SOFI", 100.0, 20.0, Some(20.0)),
                stock("NU", 1_000.0, 12.0, Some(19.0)),
            ],
            ..ParsedPositions::default()
        };
        let nav = Nav {
            total: 20_000.0,
            ..nav()
        };
        let mut screen = Screen::new(vec2(800.0, 1200.0));
        let output = draw_shares(&mut screen, &report, Some(&nav));
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word == "95% of the account"),
            "{words:?}"
        );
        let nu = Screen::position_of(&output, "NU").expect("NU");
        let sofi = Screen::position_of(&output, "SOFI").expect("SOFI");
        assert!(
            (nu.y, nu.x) < (sofi.y, sofi.x),
            "the heavy group leads: {nu:?}, {sofi:?}"
        );
    }

    #[test]
    fn the_cards_use_two_columns_only_when_the_page_is_wide() {
        assert_eq!(columns_for(320.0), 1);
        assert_eq!(columns_for(899.0), 1);
        assert_eq!(columns_for(900.0), 2);
        assert_eq!(columns_for(1088.0), 2);
    }

    /// A wide page puts the filtered cards in two columns, in the same order.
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
        let output = draw_shares(&mut screen, &report, None);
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

    /// No last price is no P&L and no moneyness: the card says so rather than inventing one.
    #[test]
    fn a_holding_without_a_last_price_says_its_pnl_is_left_out() {
        let report = ParsedPositions {
            positions: vec![stock("PATH", 250.0, 18.4, None)],
            options: vec![call("PATH", 18.0, 1.0, 1.0, 20, None)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_shares(&mut screen, &report, None));
        assert!(
            words
                .iter()
                .any(|word| word.contains("No last price in the statement")),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "In the money"),
            "{words:?}"
        );
    }

    /// The filter narrows the cards, and one that matches nothing says so.
    #[test]
    fn the_filter_narrows_the_cards() {
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let report = ParsedPositions {
            positions: vec![
                stock("NU", 300.0, 12.0, Some(13.47)),
                stock("SOFI", 100.0, 9.0, Some(15.28)),
            ],
            ..ParsedPositions::default()
        };
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(ui, &report, None, "nu");
            });
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "NU"), "{words:?}");
        assert!(!words.iter().any(|word| word == "SOFI"), "{words:?}");

        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(ui, &report, None, "zzz");
            });
        });
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word.contains("No share matches")),
            "{words:?}"
        );
    }

    /// An option in the money states how far, from the statement's own underlying price.
    #[test]
    fn an_option_in_the_money_states_its_intrinsic_amount() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(15.42))],
            options: vec![call("NU", 15.0, 3.0, 1.0, 20, Some(2.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        for expected in [
            "In the money",
            "ITM by $126.00",
            "Last price",
            "$2.00",
            "-$300.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the option card: {words:?}"
            );
        }
    }

    /// A sold put states the cash its assignment needs against the cash, as a bar and a label: the
    /// shortfall when there is one, and the plain line when no cash can be compared.
    #[test]
    fn a_sold_put_states_the_assignment_cash_and_its_cover() {
        let report = ParsedPositions {
            options: vec![put("NU", 18.0, 2.0, 20)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&nav())));
        assert!(
            words
                .iter()
                .any(|word| word == "Assignment $3,600.00 of $40,000.00 cash · 9%"),
            "{words:?}"
        );

        let mut short = nav();
        short.cash = Some(3_000.0);
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&short)));
        assert!(
            words
                .iter()
                .any(|word| word == "Assignment $3,600.00 of $3,000.00 cash · short $600.00"),
            "{words:?}"
        );

        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words
                .iter()
                .any(|word| word == "Assignment cash $3,600.00 · cash cover unknown"),
            "{words:?}"
        );
    }

    /// A USD option in a EUR account is converted into the cash's currency for its bar and label.
    #[test]
    fn a_sold_put_in_another_currency_is_converted_for_its_bar() {
        let mut option = put("NU", 20.0, 5.0, 20);
        option.currency = "USD".to_owned();
        let mut account = nav();
        account.currency = "EUR".to_owned();
        account.cash = Some(12_000.0);
        let report = ParsedPositions {
            options: vec![option],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    &report,
                    CashContext::new(Some(&account), Some(1.25)),
                    at(0),
                    &std::collections::HashMap::new(),
                    "",
                );
            });
        });
        let words = Screen::words(&output);
        assert!(
            words
                .iter()
                .any(|word| word == "Assignment €8,000.00 of €12,000.00 cash · 67% · converted"),
            "{words:?}"
        );
    }

    /// The cash bar's fraction and colours: filled by the share of the cash the assignment needs,
    /// green when covered and amber when short.
    #[test]
    fn the_cash_bar_fraction_and_colours_read_the_cover() {
        assert!((derive::assignment_fraction(2_000.0, 25_000.0) - 0.08).abs() < 1e-9);
        assert!((derive::assignment_fraction(30_000.0, 25_000.0) - 1.0).abs() < 1e-9);
        assert_eq!(assignment_colour(Coverage::CashSecured), theme::UP);
        assert_eq!(
            assignment_colour(Coverage::CashShort { shortfall: 1.0 }),
            kit::ORANGE
        );
    }

    /// The expiry label and bar, and the moneyness tones: red, amber and green.
    #[test]
    fn the_option_states_its_expiry_and_its_moneyness_tone() {
        assert_eq!(text::moneyness_tone(Moneyness::InTheMoney), kit::Tone::Bad);
        assert_eq!(text::moneyness_tone(Moneyness::Near), kit::Tone::Warning);
        assert_eq!(
            text::moneyness_tone(Moneyness::OutOfTheMoney),
            kit::Tone::Good
        );
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 15.0, 1.0, 1.0, 3, Some(1.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words.iter().any(|word| word == "Expires in 3 days"),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "Out of the money"),
            "{words:?}"
        );
        assert_eq!(text::expiry_colour(46), theme::UP);
        assert_eq!(text::expiry_colour(45), kit::ORANGE);
        assert_eq!(text::expiry_colour(22), kit::ORANGE);
        assert_eq!(text::expiry_colour(21), theme::DOWN);
        assert_eq!(text::expiry_colour(0), theme::DOWN);
        assert_eq!(text::expiry_colour(-1), theme::DOWN);
    }

    #[test]
    fn a_long_option_card_states_its_cost_and_gain() {
        let mut position = stock("NU    270115C00015000", 2.0, 3.0, Some(4.5));
        position.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            long_options: vec![position],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        for expected in [
            "Bought options",
            "Bought",
            "NU 15 Call · Jan 15, 2027",
            "Cost basis",
            "$3.00",
            "Last price",
            "$4.50",
            "$300.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the long option card: {words:?}"
            );
        }
    }

    /// The option dashboard is two groups: the contracts the account sold, then the ones it bought.
    /// No card mixes the two, and each group is ordered on its own.
    #[test]
    fn the_option_dashboard_groups_sold_and_bought_cards() {
        let mut bought = stock("SOFI  270115C00015000", 1.0, 2.0, Some(3.0));
        bought.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            options: vec![call("NU", 18.0, 1.0, 1.0, 20, None)],
            long_options: vec![bought],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in ["Sold options", "Bought options", "Sold", "Bought"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the dashboard: {words:?}"
            );
        }
        assert_eq!(words.iter().filter(|word| *word == "Sold").count(), 1);
        assert_eq!(words.iter().filter(|word| *word == "Bought").count(), 1);

        let sold_heading = Screen::position_of(&output, "Sold options").expect("the sold group");
        let sold =
            Screen::position_of(&output, "NU 18 Call · Jan 21, 2027").expect("the sold card");
        let bought_heading =
            Screen::position_of(&output, "Bought options").expect("the bought group");
        let bought_card =
            Screen::position_of(&output, "SOFI 15 Call · Jan 15, 2027").expect("the bought card");
        assert!((sold_heading.y, sold_heading.x) < (sold.y, sold.x));
        assert!((sold.y, sold.x) < (bought_heading.y, bought_heading.x));
        assert!((bought_heading.y, bought_heading.x) < (bought_card.y, bought_card.x));
    }

    /// A card with no underlying price says so with a neutral badge instead of leaving the place
    /// empty.
    #[test]
    fn an_option_without_a_price_says_no_price() {
        let report = ParsedPositions {
            options: vec![put("ORCL", 100.0, 1.0, 40)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(words.iter().any(|word| word == "No price"), "{words:?}");
        assert!(
            !words.iter().any(|word| word == "In the money"),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Out of the money"),
            "{words:?}"
        );
    }

    /// A quote-derived ITM amount carries the small mark that says where the price came from, for
    /// an underlying the statement holds as well; without a live quote the statement's own mark is
    /// read and no mark is shown.
    #[test]
    fn a_quote_priced_itm_amount_says_quote() {
        let report = ParsedPositions {
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options_with_marks(&mut screen, &report, None, &live));
        for expected in ["In the money", "ITM by $10,000.00", "· quote"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the quoted card: {words:?}"
            );
        }

        let held = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 100.0, Some(150.0))],
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let words = Screen::words(&draw_options_with_marks(&mut screen, &held, None, &live));
        assert!(
            words.iter().any(|word| word == "ITM by $10,000.00"),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "· quote"),
            "a held underlying with a live quote says so: {words:?}"
        );

        let stated = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 100.0, Some(160.0))],
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let no_quote = std::collections::HashMap::new();
        let words = Screen::words(&draw_options_with_marks(
            &mut screen,
            &stated,
            None,
            &no_quote,
        ));
        assert!(
            words.iter().any(|word| word == "ITM by $8,000.00"),
            "{words:?}"
        );
        assert!(!words.iter().any(|word| word == "· quote"), "{words:?}");
    }

    /// The dashboard says moneyness reads the latest quote first and the statement's mark as the
    /// fallback.
    #[test]
    fn the_dashboard_says_moneyness_may_use_a_quote() {
        let report = ParsedPositions {
            options: vec![call("NU", 18.0, 1.0, 1.0, 20, None)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words.iter().any(|word| word
                == "In/out of the money uses the latest quote; the statement's mark is the fallback."),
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

    /// A query set up for another section is named by the sections it did carry: the account is not
    /// the one that is empty, the query is.
    #[test]
    fn a_query_that_asks_for_another_section_names_what_it_did_carry() {
        let report = ParsedPositions {
            sections: vec!["Trades".to_owned(), "Cash Report".to_owned()],
            ..ParsedPositions::default()
        };
        let (title, detail) = no_rows(&report);
        assert_eq!(title, tr!("The statement has no Open Positions section"));
        assert!(detail.contains("Trades"), "{detail}");
        assert!(detail.contains("Cash Report"), "{detail}");
    }

    #[test]
    fn an_empty_positions_section_is_not_the_same_as_a_missing_one() {
        let empty = ParsedPositions {
            sections: vec!["Open Positions".to_owned(), "Trades".to_owned()],
            ..ParsedPositions::default()
        };
        let missing = ParsedPositions {
            sections: vec!["Trades".to_owned()],
            ..ParsedPositions::default()
        };
        assert_eq!(
            no_rows(&empty).0,
            tr!("The statement holds no open positions")
        );
        assert_ne!(no_rows(&empty).0, no_rows(&missing).0);
    }

    #[test]
    fn rows_that_are_not_holdings_point_at_the_list_under_the_page() {
        let report = ParsedPositions {
            skipped: vec![Skipped {
                symbol: "EUR.USD".to_owned(),
                category: AssetCategory::Other("CASH".to_owned()),
                reason: SkipReason::NotAChartable,
            }],
            sections: vec!["Open Positions".to_owned()],
            ..ParsedPositions::default()
        };
        let (title, detail) = no_rows(&report);
        assert_eq!(title, tr!("No holdings in the statement"));
        assert!(detail.contains("below"), "{detail}");
    }
}
