//! The short list of things the statement raises: an option about to expire, one in the money, a
//! group that is most of the account, a statement grown old, and rows or marks the statement left
//! out. Only what is present is drawn, at most four, worst first.
//!
//! Every item is a fact about the statement at its report date, never advice. Amber is time and
//! completeness; red is the one true loss state, an option the statement's own mark puts in the
//! money. There is no dismiss: an item leaves when what it names is no longer true.

use super::derive::{self, Action, Severity};
use crate::i18n::tr;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, ParsedPositions};
use eframe::egui::{self, Align, Layout, Sense, Ui, vec2};

/// What a person asked the page to do from one of the items.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Outcome {
    ShowTables,
    Refresh,
}

/// The card, when the statement has something to raise. `None` when it has nothing: the page then
/// draws no heading and no empty card.
pub(super) fn card(
    ui: &mut Ui,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    read_at: Option<i64>,
    now_ms: i64,
) -> Option<Outcome> {
    let items = derive::attention(report, nav, read_at, now_ms);
    if items.is_empty() {
        return None;
    }
    crate::ui::settings::card::section_title(ui, tr!("Needs attention"), None);
    let mut outcome = None;
    kit::card_frame(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                ui.add_space(8.0);
                kit::divider(ui);
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                let colour = match item.severity {
                    Severity::Red => theme::DOWN,
                    Severity::Amber => kit::ORANGE,
                };
                ui.painter().circle_filled(
                    egui::pos2(dot.center().x - 2.0, dot.center().y),
                    3.5,
                    colour,
                );
                ui.vertical(|ui| {
                    ui.add(
                        egui::Label::new(kit::text(
                            &item.headline,
                            size::BODY,
                            kit::SEMIBOLD,
                            theme::text_primary(),
                        ))
                        .wrap(),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(kit::text(
                            &item.detail,
                            size::CAPTION + 0.5,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ))
                        .wrap(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, action) = match item.action {
                        Action::ShowTables => (tr!("Show tables"), Outcome::ShowTables),
                        Action::Refresh => (tr!("Refresh"), Outcome::Refresh),
                    };
                    if kit::push_button(ui, None, label, true).clicked() {
                        outcome = Some(action);
                    }
                });
            });
        }
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Clicker;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption};
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;
    use eframe::egui::vec2;

    fn at(days: i64) -> i64 {
        session::at_local(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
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
            quantity,
            cost_basis_price: mark,
            cost_basis_money: Some(mark * quantity),
            mark_price: Some(mark),
            position_value: Some(mark * quantity),
            report_date: None,
        }
    }

    fn call(underlying: &str, strike: f64, days: i64) -> SoldOption {
        SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115C{:08.0}", strike * 1000.0),
            conid: None,
            right: OptionRight::Call,
            strike,
            expiry_ms: at(days),
            contracts: 1.0,
            premium: 1.0,
            currency: "USD".to_owned(),
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![stock("NU", 300.0, 16.0)],
            options: vec![call("NU", 15.0, 3)],
            ..ParsedPositions::default()
        }
    }

    /// The card draws the items the statement raises, and a click on one reports what it asks for.
    #[test]
    fn the_card_draws_the_items_and_its_action() {
        let mut screen = Clicker::new(vec2(900.0, 500.0));
        let mut outcome = None;
        {
            let mut body = |ui: &mut Ui| {
                if let Some(action) = card(ui, &report(), None, None, at(0)) {
                    outcome = Some(action);
                }
            };
            screen.frame(Vec::new(), &mut body);
            screen.frame(Vec::new(), &mut body);
            let words = screen.words();
            assert!(words.contains(&tr!("Needs attention")), "{words:?}");
            assert!(
                words.iter().any(|word| word.contains("in the money")),
                "{words:?}"
            );
            assert!(
                words.iter().any(|word| word.contains("within 7 days")),
                "{words:?}"
            );
            screen.click_text(tr!("Show tables"), &mut body);
        }
        assert_eq!(outcome, Some(Outcome::ShowTables));
    }

    /// Nothing to raise draws no card and no heading.
    #[test]
    fn a_statement_with_nothing_to_raise_draws_nothing() {
        let mut screen = Clicker::new(vec2(900.0, 300.0));
        let mut drew = true;
        {
            let mut body = |ui: &mut Ui| {
                drew = card(ui, &ParsedPositions::default(), None, None, at(0)).is_some();
            };
            screen.frame(Vec::new(), &mut body);
        }
        assert!(!drew);
    }
}
