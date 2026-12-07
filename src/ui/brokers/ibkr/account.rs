//! The cockpit's first card: what the statement says the account was worth, what that value is made
//! of, and how old the statement behind it is.
//!
//! Every figure is the statement's own: the total in the account's currency, the parts the summary
//! splits out, and the dollars the app's own rate service made of it, drawn beside it and marked as
//! an estimate. A query that does not ask for the summary says so; it never adds the positions up
//! into a value the statement did not state.

use super::derive;
use crate::format;
use crate::host::ibkr::{IbkrSnapshot, NavInUsd};
use crate::i18n::{tr, tr_n};
use crate::ui::kit::time_text::{date_text, relative_time};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, ParsedPositions};
use eframe::egui::{self, Ui};

/// The card, above everything else the statement fills. `false` when there is no statement to state
/// a value for, so the page leaves the space rather than draw an empty card.
pub(super) fn card(ui: &mut Ui, snapshot: &IbkrSnapshot, now_ms: i64) -> bool {
    let Some(report) = &snapshot.positions else {
        return false;
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        match report.nav.as_ref() {
            Some(nav) => value(ui, nav, snapshot.nav_usd.as_ref()),
            None => missing(ui, report),
        }
        context(ui, report, snapshot.read_at, now_ms);
    });
    true
}

/// The statement's figure and the estimate beside it, the parts it splits into, and the day both
/// belong to.
fn value(ui: &mut Ui, nav: &Nav, usd: Option<&NavInUsd>) {
    ui.label(kit::text(
        tr!("Account value"),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(kit::text(
            format::amount(nav.total, &nav.currency),
            size::TITLE2 + 8.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        if let Some(usd) = usd {
            ui.add_space(12.0);
            ui.label(kit::text(
                estimate(usd.total),
                size::TITLE2,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        }
    });
    ui.add_space(2.0);
    ui.label(kit::text(
        tr!("Statement values, not live prices."),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_tertiary(),
    ));
    parts(ui, nav);
    caption(ui, nav, usd);
}

/// What the value is made of, in the statement's own currency, with a part the summary does not
/// split out left out rather than drawn as none.
fn parts(ui: &mut Ui, nav: &Nav) {
    let parts: Vec<String> = [
        nav.cash.map(|value| {
            tr!(
                "Cash {amount}",
                amount = format::amount(value, &nav.currency)
            )
        }),
        nav.stocks.map(|value| {
            tr!(
                "Stock {amount}",
                amount = format::amount(value, &nav.currency)
            )
        }),
        nav.options.map(|value| {
            tr!(
                "Options {amount}",
                amount = format::amount(value, &nav.currency)
            )
        }),
        nav.bonds.map(|value| {
            tr!(
                "Bonds {amount}",
                amount = format::amount(value, &nav.currency)
            )
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(kit::text(
            parts.join(" · "),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// The days the figures belong to: the statement's report date and the day of the rate.
fn caption(ui: &mut Ui, nav: &Nav, usd: Option<&NavInUsd>) {
    let mut parts: Vec<String> = Vec::new();
    if let Some(day) = nav.report_date {
        parts.push(tr!("as of {date}", date = date_text(day)));
    }
    if let Some(usd) = usd {
        parts.push(tr!(
            "dollars at the {date} ECB rate",
            date = date_text(usd.rate_ms)
        ));
    }
    if parts.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(kit::text(
            parts.join(" · "),
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// What the card says when the query carries no summary: the positions are not added up into a
/// figure the statement never stated.
fn missing(ui: &mut Ui, report: &ParsedPositions) {
    ui.label(kit::text(
        tr!("Account value"),
        size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    ui.add_space(4.0);
    ui.label(kit::text(
        tr!("The account's value is not in this query."),
        size::TITLE2 - 2.0,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(kit::text(
            if report.has_nav_section() {
                tr!(
                    "The statement's Equity Summary in Base section carries no total for this \
                     account."
                )
                .to_owned()
            } else {
                tr!(
                    "Ask for the Equity Summary in Base section in the Flex query on IBKR's site, \
                     then refresh."
                )
                .to_owned()
            },
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

/// How old the statement is and what it lists: the read time on its own line, then the counts the
/// cockpit leads with.
fn context(ui: &mut Ui, report: &ParsedPositions, read_at: Option<i64>, now_ms: i64) {
    let counts = derive::counts(report, now_ms);
    let mut context: Vec<String> = Vec::new();
    if let Some(read_at) = read_at {
        context.push(tr!("read {when}", when = relative_time(now_ms, read_at)));
    }
    if !context.is_empty() {
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(kit::text(
                context.join(" · "),
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    }
    ui.add_space(6.0);
    let text = [
        tr_n!(counts.positions, "{count} position", "{count} positions"),
        tr_n!(
            counts.short_options,
            "{count} short option",
            "{count} short options"
        ),
        tr_n!(
            counts.expiring,
            "{count} expiring in 30 days",
            "{count} expiring in 30 days"
        ),
    ]
    .join(" · ");
    ui.add(
        egui::Label::new(kit::text(
            text,
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_primary(),
        ))
        .wrap(),
    );
}

/// The dollars, marked as the estimate they are: the rate is the market's rather than IBKR's.
fn estimate(dollars: f64) -> String {
    format!("≈ {}", format::amount(dollars, "USD"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use degenview_broker_core::{AssetCategory, ParsedPositions, Position};
    use eframe::egui::{FullOutput, vec2};
    use std::sync::Arc;

    fn nav() -> Nav {
        Nav {
            account: "U17754834".to_owned(),
            currency: "EUR".to_owned(),
            total: 86_127.711_446_018,
            cash: Some(24_915.034_089_418),
            stocks: Some(48_205.189_404_4),
            options: Some(-5_095.915_636_7),
            bonds: Some(1_230.44),
            report_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z"),
        }
    }

    fn usd() -> NavInUsd {
        NavInUsd {
            total: 93_327.986_556,
            rate: 1.0836,
            rate_ms: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                .expect("a day"),
        }
    }

    fn position() -> Position {
        Position {
            account: "U17754834".to_owned(),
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
        }
    }

    fn snapshot(nav: Option<Nav>, usd: Option<NavInUsd>, positions: bool) -> IbkrSnapshot {
        let mut snapshot = IbkrSnapshot {
            nav_usd: usd,
            read_at: Some(1_796_169_600_000),
            ..IbkrSnapshot::default()
        };
        if positions {
            snapshot.positions = Some(Arc::new(ParsedPositions {
                positions: vec![position()],
                nav,
                sections: vec!["Open Positions".to_owned()],
                ..ParsedPositions::default()
            }));
        }
        snapshot
    }

    fn draw(snapshot: &IbkrSnapshot) -> FullOutput {
        let mut screen = Screen::new(vec2(900.0, 360.0));
        let now = 1_796_169_600_000 + 2 * 3_600_000;
        draw_on(&mut screen, snapshot, now)
    }

    fn draw_on(screen: &mut Screen, snapshot: &IbkrSnapshot, now: i64) -> FullOutput {
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                card(ui, snapshot, now);
            });
        })
    }

    #[test]
    fn the_card_states_the_value_its_parts_and_the_statement_context() {
        let words = Screen::words(&draw(&snapshot(Some(nav()), Some(usd()), true)));
        for expected in [
            "Account value",
            "€86,127.71",
            "≈ $93,327.99",
            "Cash €24,915.03 · Stock €48,205.19 · Options -€5,095.92 · Bonds €1,230.44",
            "Statement values, not live prices.",
            "1 position · 0 short options · 0 expiring in 30 days",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not in the card: {words:?}"
            );
        }
        assert!(
            words.iter().any(|word| word.starts_with("read 2 hr. ago")),
            "{words:?}"
        );
    }

    #[test]
    fn without_a_rate_the_statement_figure_stands_alone() {
        let words = Screen::words(&draw(&snapshot(Some(nav()), None, true)));
        assert!(words.iter().any(|word| word == "€86,127.71"), "{words:?}");
        assert!(!words.iter().any(|word| word.contains('$')), "{words:?}");
    }

    /// A query without the summary says the value is not in it, and names the section to ask for.
    #[test]
    fn a_statement_without_a_summary_says_so_instead_of_adding_the_positions_up() {
        let words = Screen::words(&draw(&snapshot(None, None, true)));
        assert!(
            words
                .iter()
                .any(|word| word == "The account's value is not in this query."),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word.contains("Equity Summary")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word.starts_with("1 position ·")),
            "the counts still stand: {words:?}"
        );
    }

    #[test]
    fn a_statement_not_read_draws_no_card() {
        let mut screen = Screen::new(vec2(900.0, 360.0));
        let output = draw_on(&mut screen, &snapshot(None, None, false), 0);
        assert!(Screen::words(&output).is_empty());
    }
}
