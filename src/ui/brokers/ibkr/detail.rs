//! The sheet a share card's Detail opens: the shares' figures, the fills for the underlying, the
//! options the statement closed and the raw rows it wrote. Options are not reachable from here:
//! each one is a card of its own on the page, and the card carries everything needed.
//!
//! Read-only, like the page: nothing here changes the statement or places an order.

use super::activity::{self, Filter};
use super::derive::{self, ShareCard};
use super::text::{contract_parts, money, price, shares, side_label, side_tint, signed_percent};
use crate::format;
use crate::host::ibkr::IbkrSnapshot;
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::kit::time_text::compact_text;
use crate::ui::kit::{self, sheet, size};
use crate::ui::theme;
use degenview_broker_core::{OptionRight, SoldOption, Trade};
use eframe::egui::{self, Ui};

/// The sheet, while a share card's detail is open. `key` is the underlying's market key. Returns
/// whether the sheet asked to close.
pub(super) fn show(ctx: &egui::Context, snapshot: &IbkrSnapshot, key: &str) -> bool {
    let Some(report) = snapshot.positions.as_deref() else {
        return true;
    };
    let cards = derive::share_cards(report);
    let Some(card) = cards.iter().find(|card| card.key == key) else {
        // The statement changed under the sheet and no longer holds this underlying.
        return true;
    };
    let mut close = false;
    let (_, escaped) =
        sheet::show_escapable(ctx, egui::Id::unique("ibkr-detail-sheet"), 680.0, |ui| {
            ui.add_space(22.0);
            sheet::inset(ui, |ui| {
                sheet::header(
                    ui,
                    Icon::Briefcase,
                    &card.ticker,
                    if card.description.trim().is_empty() {
                        tr!("Holding detail")
                    } else {
                        &card.description
                    },
                    theme::text_secondary(),
                );
                ui.add_space(14.0);
                summary(ui, card, report.nav.as_ref());
                fills(ui, report, key);
                closed(ui, report, key);
                raw(ui, snapshot, key);
            });
            sheet::footer(ui, |ui| {
                if kit::sheet_button(ui, tr!("Close"), false, true).clicked() {
                    close = true;
                }
            });
        });
    close || escaped
}

/// The shares as one group of figures.
fn summary(ui: &mut Ui, card: &ShareCard, nav: Option<&degenview_broker_core::Nav>) {
    let currency = card.currency();
    let mut parts: Vec<String> = Vec::new();
    parts.push(tr!("Shares: {quantity}", quantity = shares(card.shares())));
    if let Some((basis, currency)) = card.cost_basis().zip(currency) {
        parts.push(tr!("cost basis {price}", price = price(basis, currency)));
    }
    if let Some((last, currency)) = card.last_price().zip(currency) {
        parts.push(tr!("last price {price}", price = price(last, currency)));
    }
    if let Some((value, currency)) = card.value().zip(currency) {
        parts.push(tr!(
            "value {amount}",
            amount = format::amount(value, currency)
        ));
    }
    if let (Some(gain), Some(currency)) = (card.unrealized(), currency) {
        parts.push(match card.unrealized_percent() {
            Some(percent) => tr!(
                "P&L at last price {amount} ({percent})",
                amount = format::amount(gain, currency),
                percent = signed_percent(percent)
            ),
            None => tr!(
                "P&L at last price {amount}",
                amount = format::amount(gain, currency)
            ),
        });
    }
    if let Some(weight) = card.weight(nav) {
        parts.push(tr!(
            "weight {percent}",
            percent = super::text::whole_percent(weight)
        ));
    }
    line(ui, &parts.join(" · "), theme::text_primary());
    ui.add_space(12.0);
    kit::divider(ui);
    ui.add_space(12.0);
}

/// The fills for this underlying, from the three sections.
fn fills(ui: &mut Ui, report: &degenview_broker_core::ParsedPositions, key: &str) {
    let rows: Vec<activity::Row<'_>> = activity::all_rows(report, Filter::All)
        .into_iter()
        .filter(|row| fill_about(&row.fill, key))
        .collect();
    if rows.is_empty() {
        return;
    }
    heading(ui, tr!("Fills"));
    for row in rows {
        let side = side_label(row.fill.side);
        let colour = side_tint(row.fill.side);
        ui.horizontal_wrapped(|ui| {
            ui.label(kit::text(
                compact_text(row.fill.at_ms),
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            ui.label(kit::text(side, size::CAPTION + 0.5, kit::SEMIBOLD, colour));
            ui.label(kit::text(
                symbol(&row.fill),
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_primary(),
            ));
            let value = match row.kind {
                activity::Kind::Shares => row.fill.quantity * row.fill.price,
                activity::Kind::Options => {
                    row.fill.quantity * row.fill.price * derive::SHARES_PER_CONTRACT
                }
                activity::Kind::Bonds => row.fill.quantity * row.fill.price / 100.0,
            };
            ui.label(kit::text(
                tr!(
                    "{quantity} at {price} = {value}",
                    quantity = shares(row.fill.quantity),
                    price = price(row.fill.price, &row.fill.currency),
                    value = money(value, &row.fill.currency)
                ),
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
        ui.add_space(4.0);
    }
    ui.add_space(8.0);
    kit::divider(ui);
    ui.add_space(12.0);
}

/// The options the statement closed for this underlying.
fn closed(ui: &mut Ui, report: &degenview_broker_core::ParsedPositions, key: &str) {
    let closed: Vec<SoldOption> = derive::closed(report)
        .into_iter()
        .filter(|option| degenview_broker_core::market_key(&option.underlying) == key)
        .collect();
    if closed.is_empty() {
        return;
    }
    heading(ui, tr!("Closed options"));
    for option in closed {
        let contract = contract_parts(
            &option.underlying,
            option.right,
            option.strike,
            derive::expiry_day(&option),
        );
        line(ui, &contract, theme::text_primary());
        let mut parts = vec![
            tr!(
                "{contracts} contracts",
                contracts = shares(option.contracts)
            ),
            tr!(
                "sold at {price}",
                price = price(option.premium, &option.currency)
            ),
        ];
        if let Some(paid) = option.bought_back {
            parts.push(tr!(
                "bought back at {price}",
                price = price(paid, &option.currency)
            ));
        }
        if let Some(profit) = option.profit() {
            let colour = if profit < 0.0 {
                theme::DOWN
            } else if profit > 0.0 {
                theme::UP
            } else {
                theme::text_primary()
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(kit::text(
                    parts.join(" · "),
                    size::CAPTION + 0.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                ui.label(kit::text(
                    tr!(
                        "realized {amount}",
                        amount = money(profit, &option.currency)
                    ),
                    size::CAPTION + 0.5,
                    kit::SEMIBOLD,
                    colour,
                ));
            });
        } else {
            line(ui, &parts.join(" · "), theme::text_secondary());
        }
        ui.add_space(8.0);
    }
    ui.add_space(4.0);
    kit::divider(ui);
    ui.add_space(12.0);
}

/// The statement's own rows for this underlying, as the delivery wrote them.
fn raw(ui: &mut Ui, snapshot: &IbkrSnapshot, key: &str) {
    let Some(report) = &snapshot.report else {
        return;
    };
    let mut rows: Vec<String> = Vec::new();
    for section in &report.sections {
        for row in &section.rows {
            if row.iter().any(|cell| about(cell.text(), key)) {
                let cells: Vec<String> = row
                    .iter()
                    .map(|cell| cell.text().trim().to_owned())
                    .filter(|text| !text.is_empty())
                    .collect();
                rows.push(tr!(
                    "{section}: {row}",
                    section = section.name,
                    row = cells.join(" · ")
                ));
            }
        }
    }
    if rows.is_empty() {
        return;
    }
    heading(ui, tr!("Raw statement rows"));
    for row in rows.iter().take(8) {
        line(ui, row, theme::text_secondary());
    }
    if rows.len() > 8 {
        let more = rows.len() - 8;
        line(
            ui,
            &tr!("{count} more rows", count = more),
            theme::text_tertiary(),
        );
    }
}

/// Whether a statement cell names `key`: its own market, or the underlying of the contract it is.
fn about(text: &str, key: &str) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    degenview_broker_core::market_key(text) == key
        || degenview_broker_core::option::parse_occ(text)
            .is_some_and(|contract| degenview_broker_core::market_key(&contract.underlying) == key)
}

/// Whether a fill is of `key`, directly or through the contract it fills.
fn fill_about(fill: &Trade, key: &str) -> bool {
    degenview_broker_core::market_key(&fill.symbol) == key
        || degenview_broker_core::option::parse_occ(&fill.symbol)
            .is_some_and(|contract| degenview_broker_core::market_key(&contract.underlying) == key)
}

/// The symbol a fill names, with a contract read out of its symbol.
fn symbol(fill: &Trade) -> String {
    if let Some(contract) = degenview_broker_core::option::parse_occ(&fill.symbol) {
        return match contract.right {
            OptionRight::Call => tr!(
                "{underlying} {strike} Call",
                underlying = contract.underlying,
                strike = super::text::strike_text(contract.strike)
            ),
            OptionRight::Put => tr!(
                "{underlying} {strike} Put",
                underlying = contract.underlying,
                strike = super::text::strike_text(contract.strike)
            ),
        };
    }
    fill.symbol.trim().to_owned()
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(kit::text(
        text,
        size::HEADLINE,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add_space(6.0);
}

fn line(ui: &mut Ui, text: &str, colour: egui::Color32) {
    ui.add(egui::Label::new(kit::text(text, size::CAPTION + 0.5, kit::REGULAR, colour)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{
        AssetCategory, OptionRight, ParsedPositions, Position, SoldOption, Trade, TradeSide,
    };
    use degenview_market_core::calendar::days_from_civil;
    use degenview_market_core::market::session;
    use eframe::egui::vec2;
    use std::sync::Arc;

    fn at(days: i64) -> i64 {
        session::at_local(days_from_civil(2027, 1, 1) + days, session::OPEN_MS)
    }

    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![Position {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "NU".to_owned(),
                description: "Nu Holdings Ltd - Class A".to_owned(),
                category: AssetCategory::Stock,
                listing_exchange: "NYSE".to_owned(),
                currency: "USD".to_owned(),
                quantity: 300.0,
                cost_basis_price: 12.0,
                cost_basis_money: Some(3_600.0),
                mark_price: Some(13.47),
                position_value: Some(4_041.0),
                report_date: None,
            }],
            options: vec![SoldOption {
                underlying: "NU".to_owned(),
                symbol: "NU    270115C00018000".to_owned(),
                conid: None,
                right: OptionRight::Call,
                strike: 18.0,
                expiry_ms: at(20),
                contracts: 3.0,
                premium: 6.5,
                currency: "USD".to_owned(),
                mark_price: None,
                sold_at_ms: Some(at(-10)),
                closed_at_ms: None,
                bought_back: None,
            }],
            trades: vec![Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "NU".to_owned(),
                category: AssetCategory::Stock,
                currency: "USD".to_owned(),
                side: TradeSide::Buy,
                quantity: 300.0,
                price: 12.0,
                at_ms: at(-10),
            }],
            ..ParsedPositions::default()
        }
    }

    /// The share sheet states the figures and the fills, and carries no way into an option: each
    /// contract is a card of its own on the page.
    #[test]
    fn the_share_sheet_states_the_shares_and_the_fills_but_no_option() {
        let snapshot = IbkrSnapshot {
            positions: Some(Arc::new(report())),
            ..IbkrSnapshot::default()
        };
        let mut screen = Screen::new(vec2(900.0, 700.0));
        for _ in 0..4 {
            screen.run(Vec::new(), |ui| {
                ui.painter()
                    .rect_filled(ui.max_rect(), 0.0, theme::background());
                let _ = show(ui.ctx(), &snapshot, "NU");
            });
        }
        let words = Screen::words(&screen.run(Vec::new(), |ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, theme::background());
            let _ = show(ui.ctx(), &snapshot, "NU");
        }));
        for expected in ["NU", "Fills", "Close"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not in the sheet: {words:?}"
            );
        }
        assert!(
            words.iter().any(|word| word.starts_with("Shares: 300")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word.contains("last price $13.47")),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word.contains("Call ·")),
            "an option is not reachable from the share sheet: {words:?}"
        );
        assert!(!words.iter().any(|word| word == "Show tables"), "{words:?}");
    }

    /// The sheet as a person sees it: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib
    /// broker_detail_gallery -- --ignored`.
    #[test]
    #[ignore = "writes images for a person to look at: DEGENVIEW_GALLERY_DIR=… cargo test --lib broker_detail_gallery -- --ignored"]
    fn broker_detail_gallery() {
        use crate::ui::render_tests::gallery_dir;
        use crate::ui::theme::{AppTheme, apply};
        let snapshot = IbkrSnapshot {
            positions: Some(Arc::new(report())),
            ..IbkrSnapshot::default()
        };
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let mut screen = Screen::new(vec2(780.0, 760.0));
            apply(&screen.ctx, app_theme);
            for _ in 0..3 {
                screen.run(Vec::new(), |ui| {
                    ui.painter()
                        .rect_filled(ui.max_rect(), 0.0, theme::background());
                    let _ = show(ui.ctx(), &snapshot, "NU");
                });
            }
            let output = screen.run(Vec::new(), |ui| {
                ui.painter()
                    .rect_filled(ui.max_rect(), 0.0, theme::background());
                let _ = show(ui.ctx(), &snapshot, "NU");
            });
            if gallery_dir().is_some() {
                screen.save(&format!("broker-detail-{name}"), output);
            }
        }
    }

    #[test]
    fn a_raw_row_is_about_the_underlying_or_its_contract() {
        assert!(about("NU", "NU"));
        assert!(about("NU    270115C00018000", "NU"));
        assert!(!about("300", "NU"));
        assert!(!about("SOFI", "NU"));
    }
}
