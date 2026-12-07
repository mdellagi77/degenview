//! The last fills the statement carries, newest first, with a filter for the shares, the contracts
//! and the bonds, and the options the statement closed with what each trade made.
//!
//! A fill's value is what the statement's own price and quantity make of it: shares are their
//! quantity times their price, a contract is its contracts times its premium over the hundred shares
//! it stands for, and a bond is its face value times the percentage of face it was quoted at. No
//! realized stock P&L is reconstructed here; that is not what the statement says.

use super::derive;
use super::option_fills::{contract_from_symbol, contract_parts};
use super::positions::{money, price, shares};
use super::trades::{side_label, side_tint};
use crate::format;
use crate::i18n::{tr, tr_n};
use crate::ui::kit::table::{self, col};
use crate::ui::kit::time_text::compact_text;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{ParsedPositions, SoldOption, Trade};
use eframe::egui::{self, Ui};

/// How many fills the list shows.
const RECENT: usize = 10;
/// How many closed options the summary lists before counting the rest.
const CLOSED_SHOWN: usize = 6;

/// Which fills the list holds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Filter {
    #[default]
    All,
    Shares,
    Options,
    Bonds,
}

impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::All => tr!("All"),
            Self::Shares => tr!("Shares"),
            Self::Options => tr!("Options"),
            Self::Bonds => tr!("Bonds"),
        }
    }

    fn holds(self, kind: Kind) -> bool {
        match self {
            Self::All => true,
            Self::Shares => kind == Kind::Shares,
            Self::Options => kind == Kind::Options,
            Self::Bonds => kind == Kind::Bonds,
        }
    }
}

/// What a fill traded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Shares,
    Options,
    Bonds,
}

/// One fill and what it traded.
pub(super) struct Row<'a> {
    pub kind: Kind,
    pub fill: &'a Trade,
}

/// Every fill the filter holds, newest first: what the detail sheet reads for one underlying.
pub(super) fn all_rows(report: &ParsedPositions, filter: Filter) -> Vec<Row<'_>> {
    let mut rows: Vec<Row<'_>> = report
        .trades
        .iter()
        .map(|fill| Row {
            kind: Kind::Shares,
            fill,
        })
        .chain(report.option_fills.iter().map(|fill| Row {
            kind: Kind::Options,
            fill,
        }))
        .chain(report.bond_fills.iter().map(|fill| Row {
            kind: Kind::Bonds,
            fill,
        }))
        .filter(|row| filter.holds(row.kind))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.fill.at_ms));
    rows
}

/// The fills the filter holds, newest first, at most [`RECENT`] of them.
pub(super) fn rows(report: &ParsedPositions, filter: Filter) -> Vec<Row<'_>> {
    let mut rows = all_rows(report, filter);
    rows.truncate(RECENT);
    rows
}

/// The section: the filter, the fills, and the closed options under them.
pub(super) fn section(ui: &mut Ui, report: &ParsedPositions, filter: &mut Filter) {
    let rows = rows(report, *filter);
    if report.trades.is_empty() && report.option_fills.is_empty() && report.bond_fills.is_empty() {
        crate::ui::settings::card::section_title(ui, tr!("Recent activity"), None);
        note(ui, tr!("The statement carries no fills.").to_owned());
        return;
    }
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Recent activity"),
            15.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            kit::segmented(
                ui,
                ui.scope_id().with("ibkr-activity-filter"),
                &[
                    (Filter::All, Filter::All.label()),
                    (Filter::Shares, Filter::Shares.label()),
                    (Filter::Options, Filter::Options.label()),
                    (Filter::Bonds, Filter::Bonds.label()),
                ],
                filter,
            );
        });
    });
    ui.add_space(4.0);
    ui.label(kit::text(
        tr!("The last fills the statement carries, newest first."),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    ui.add_space(8.0);
    if rows.is_empty() {
        note(ui, tr!("No fill matches this filter.").to_owned());
    } else {
        fills(ui, &rows);
    }
    closed(ui, report);
}

/// The fills table: when, what traded, the side, the quantity, the price and what the fill came to.
fn fills(ui: &mut Ui, rows: &[Row<'_>]) {
    let whens: Vec<String> = rows
        .iter()
        .map(|row| compact_text(row.fill.at_ms))
        .collect();
    let symbols: Vec<String> = rows.iter().map(|row| symbol(row)).collect();
    let sides = [tr!("Buy"), tr!("Sell")];
    let prices: Vec<String> = rows.iter().map(|row| price_text(row)).collect();
    let values: Vec<String> = rows.iter().map(|row| value_text(row)).collect();
    let quantities: Vec<String> = rows.iter().map(|row| shares(row.fill.quantity)).collect();

    let when = table::texts_width(ui, 92.0, whens.iter().map(String::as_str));
    let symbol = table::texts_width(ui, 130.0, symbols.iter().map(String::as_str));
    let side = table::tags_width(ui, 56.0, sides);
    let quantity = table::texts_width(ui, 78.0, quantities.iter().map(String::as_str));
    let price = table::texts_width(ui, 84.0, prices.iter().map(String::as_str));
    let value = table::texts_width(ui, 96.0, values.iter().map(String::as_str));
    let columns = [
        col(tr!("When"), when, 0.6, false),
        col(tr!("Symbol"), symbol, 1.2, false),
        col(tr!("Side"), side, 0.0, false),
        col(tr!("Quantity"), quantity, 0.4, true),
        col(tr!("Price"), price, 0.5, true),
        col(tr!("Value"), value, 0.6, true),
    ];
    table::show_rows(
        ui,
        "ibkr-recent-fills",
        &columns,
        rows.len(),
        false,
        |ui, row, column| {
            let fill = &rows[row];
            match column {
                0 => table::figure(ui, &whens[row], theme::text_secondary()),
                1 => table::text_cell(ui, &symbols[row], theme::text_primary()),
                2 => table::tag(ui, side_label(fill.fill.side), side_tint(fill.fill.side)),
                3 => table::figure(ui, &quantities[row], theme::text_primary()),
                4 => table::figure(ui, &prices[row], theme::text_primary()),
                _ => table::figure(ui, &values[row], theme::text_primary()),
            }
        },
    );
}

/// The closed options, one row per trade: the contract, the contracts, what it was sold for, what
/// it was bought back for and what it made. A contract carried into its expiry was bought back for
/// nothing, and the statement's row says so.
fn closed(ui: &mut Ui, report: &ParsedPositions) {
    let closed = derive::closed(report);
    if closed.is_empty() {
        return;
    }
    ui.add_space(18.0);
    crate::ui::settings::card::section_title(
        ui,
        tr!("Closed options"),
        Some(tr!(
            "The contracts the statement closed, and what each trade made."
        )),
    );
    let shown: Vec<&SoldOption> = closed.iter().take(CLOSED_SHOWN).collect();
    let contracts: Vec<String> = shown
        .iter()
        .map(|option| {
            contract_parts(
                &option.underlying,
                option.right,
                option.strike,
                derive::expiry_day(option),
            )
        })
        .collect();
    let counts: Vec<String> = shown
        .iter()
        .map(|option| shares(option.contracts))
        .collect();
    let sold: Vec<String> = shown
        .iter()
        .map(|option| price(option.premium, &option.currency))
        .collect();
    let bought: Vec<String> = shown
        .iter()
        .map(|option| match option.bought_back {
            Some(paid) => price(paid, &option.currency),
            None => "—".to_owned(),
        })
        .collect();
    let made: Vec<String> = shown
        .iter()
        .map(|option| {
            option
                .profit()
                .map_or_else(|| "—".to_owned(), |value| money(value, &option.currency))
        })
        .collect();

    let contract = table::texts_width(ui, 170.0, contracts.iter().map(String::as_str));
    let count = table::texts_width(ui, 78.0, counts.iter().map(String::as_str));
    let sold_width = table::texts_width(ui, 84.0, sold.iter().map(String::as_str));
    let bought_width = table::texts_width(ui, 94.0, bought.iter().map(String::as_str));
    let made_width = table::texts_width(ui, 100.0, made.iter().map(String::as_str));
    let columns = [
        col(tr!("Contract"), contract, 1.2, false),
        col(tr!("Contracts"), count, 0.4, true),
        col(tr!("Sold at"), sold_width, 0.4, true),
        col(tr!("Bought back at"), bought_width, 0.5, true),
        col(tr!("Realized P&L"), made_width, 0.5, true),
    ];
    table::show_rows(
        ui,
        "ibkr-closed-options",
        &columns,
        shown.len(),
        false,
        |ui, row, column| {
            let option = shown[row];
            match column {
                0 => table::text_cell(ui, &contracts[row], theme::text_primary()),
                1 => table::figure(ui, &counts[row], theme::text_primary()),
                2 => table::figure(ui, &sold[row], theme::text_primary()),
                3 => table::figure(ui, &bought[row], theme::text_primary()),
                _ => {
                    let colour = option.profit().map_or(theme::text_primary(), |value| {
                        if value < 0.0 {
                            theme::DOWN
                        } else if value > 0.0 {
                            theme::UP
                        } else {
                            theme::text_primary()
                        }
                    });
                    table::figure(ui, &made[row], colour);
                }
            }
        },
    );
    if closed.len() > CLOSED_SHOWN {
        let more = closed.len() - CLOSED_SHOWN;
        note(
            ui,
            tr_n!(
                more,
                "{count} more closed trade",
                "{count} more closed trades"
            ),
        );
    }
}

/// The symbol a row names: a contract is read out of its symbol as the option fills table does.
fn symbol(row: &Row<'_>) -> String {
    match row.kind {
        Kind::Options => contract_from_symbol(&row.fill.symbol),
        Kind::Shares | Kind::Bonds => row.fill.symbol.trim().to_owned(),
    }
}

/// The price as the fill states it: a share's price, a contract's premium, a bond's percentage.
fn price_text(row: &Row<'_>) -> String {
    match row.kind {
        Kind::Bonds => super::bonds::percent(row.fill.price),
        Kind::Shares | Kind::Options => price(row.fill.price, &row.fill.currency),
    }
}

/// What the fill came to in its own currency.
fn value_text(row: &Row<'_>) -> String {
    let value = match row.kind {
        Kind::Shares => row.fill.quantity * row.fill.price,
        Kind::Options => row.fill.quantity * row.fill.price * derive::SHARES_PER_CONTRACT,
        Kind::Bonds => row.fill.quantity * row.fill.price / 100.0,
    };
    format::amount(value, &row.fill.currency)
}

/// A comment under a table.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{AssetCategory, TradeSide};
    use eframe::egui::vec2;

    fn fill(
        kind: Kind,
        symbol: &str,
        side: TradeSide,
        quantity: f64,
        price: f64,
        at_ms: i64,
    ) -> Trade {
        let category = match kind {
            Kind::Shares => AssetCategory::Stock,
            Kind::Options => AssetCategory::Other("OPT".to_owned()),
            Kind::Bonds => AssetCategory::Other("BOND".to_owned()),
        };
        Trade {
            account: "U1234567".to_owned(),
            conid: None,
            symbol: symbol.to_owned(),
            category,
            currency: "USD".to_owned(),
            side,
            quantity,
            price,
            at_ms,
        }
    }

    fn report() -> ParsedPositions {
        ParsedPositions {
            trades: vec![
                fill(
                    Kind::Shares,
                    "NU",
                    TradeSide::Buy,
                    100.0,
                    12.0,
                    1_770_126_000_000,
                ),
                fill(
                    Kind::Shares,
                    "SOFI",
                    TradeSide::Sell,
                    50.0,
                    15.0,
                    1_770_212_400_000,
                ),
            ],
            option_fills: vec![fill(
                Kind::Options,
                "NU    270115C00018000",
                TradeSide::Sell,
                2.0,
                6.5,
                1_770_300_000_000,
            )],
            bond_fills: vec![fill(
                Kind::Bonds,
                "US912828XG87",
                TradeSide::Buy,
                10_000.0,
                98.5156,
                1_770_400_000_000,
            )],
            ..ParsedPositions::default()
        }
    }

    /// The fill the filter holds, newest first, and the value its own kind makes of it.
    #[test]
    fn the_fills_are_filtered_newest_first_and_valued_by_their_kind() {
        let report = report();
        let all = rows(&report, Filter::All);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].fill.symbol, "US912828XG87");
        let options = rows(&report, Filter::Options);
        assert_eq!(options.len(), 1);
        assert_eq!(value_text(&options[0]), "$1,300.00");
        let shares = rows(&report, Filter::Shares);
        assert_eq!(shares.len(), 2);
        assert_eq!(value_text(&shares[0]), "$750.00");
        let bonds = rows(&report, Filter::Bonds);
        assert_eq!(bonds.len(), 1);
        assert_eq!(value_text(&bonds[0]), "$9,851.56");
        assert_eq!(price_text(&bonds[0]), "98.5156%");
    }

    /// The table is drawn with the filter's choices and the fills it holds, and a filter with no
    /// fill says so.
    #[test]
    fn the_section_draws_the_fills_and_says_when_a_filter_holds_none() {
        let report = report();
        let mut screen = Screen::new(vec2(1200.0, 560.0));
        let mut filter = Filter::All;
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| section(ui, &report, &mut filter));
        });
        let words = Screen::words(&output);
        for expected in [
            "Recent activity",
            "All",
            "Shares",
            "Options",
            "Bonds",
            "NU",
            "NU 18 Call · Jan 15, 2027",
            "US912828XG87",
            "$1,300.00",
            "$9,851.56",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not in the activity: {words:?}"
            );
        }

        let mut options = Filter::Options;
        let report = ParsedPositions {
            trades: vec![fill(Kind::Shares, "NU", TradeSide::Buy, 100.0, 12.0, 1)],
            ..ParsedPositions::default()
        };
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| section(ui, &report, &mut options));
        });
        let words = Screen::words(&output);
        assert!(
            words
                .iter()
                .any(|word| word == "No fill matches this filter."),
            "{words:?}"
        );
    }

    /// A closed option is a row under the fills, with what the trade made.
    #[test]
    fn the_closed_options_name_what_each_trade_made() {
        let mut report = report();
        report.options = Vec::new();
        report.option_fills = vec![
            fill(
                Kind::Options,
                "SOFI  270115C00015000",
                TradeSide::Sell,
                2.0,
                6.5,
                1_770_126_000_000,
            ),
            fill(
                Kind::Options,
                "SOFI  270115C00015000",
                TradeSide::Buy,
                2.0,
                2.5,
                1_770_212_400_000,
            ),
        ];
        let mut screen = Screen::new(vec2(1200.0, 640.0));
        let mut filter = Filter::All;
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| section(ui, &report, &mut filter));
        });
        let words = Screen::words(&output);
        for expected in [
            "Closed options",
            "SOFI 15 Call · Jan 15, 2027",
            "Sold at",
            "Bought back at",
            "Realized P&L",
            "$800.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not in the closed summary: {words:?}"
            );
        }
    }
}
