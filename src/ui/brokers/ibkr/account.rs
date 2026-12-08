//! The cockpit's first card: what the statement says the account was worth, what that value is made
//! of, and how old the statement behind it is.
//!
//! Every figure is the statement's own: the total in the account's currency, the parts the summary
//! splits out, and the dollars the app's own rate service made of it, drawn beside it and marked as
//! an estimate. A query that does not ask for the summary says so; it never adds the positions up
//! into a value the statement did not state.

use super::bar;
use super::derive::{self, AssignmentSummary, CashContext};
use super::text::{signed_money, signed_percent, whole_percent};
use crate::format;
use crate::host::ibkr::{IbkrSnapshot, NavInUsd};
use crate::i18n::{tr, tr_n};
use crate::ui::kit::time_text::{date_text, relative_time};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, ParsedPositions, YearToDate};
use eframe::egui::{self, Ui};

/// The card, above everything else the statement fills. `false` when there is no statement to state
/// a value for, so the page leaves the space rather than draw an empty card.
pub(super) fn card(ui: &mut Ui, snapshot: &IbkrSnapshot, cash: CashContext, now_ms: i64) -> bool {
    let Some(report) = &snapshot.positions else {
        return false;
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        match report.nav.as_ref() {
            Some(nav) => value(
                ui,
                nav,
                snapshot.nav_usd.as_ref(),
                report.year_to_date.as_ref(),
            ),
            None => missing(ui, report),
        }
        assignment(ui, report, cash);
        context(ui, report, snapshot.read_at, now_ms);
    });
    true
}

/// The statement's figure and the estimate beside it, the year it is measured from, the parts it
/// splits into, and the day both belong to.
fn value(ui: &mut Ui, nav: &Nav, usd: Option<&NavInUsd>, ytd: Option<&YearToDate>) {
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
        let (text, colour) = ytd_line(ytd);
        ui.add_space(12.0);
        ui.label(kit::text(text, size::TITLE2 - 7.0, kit::SEMIBOLD, colour));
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

/// The assignment cash every open sold put needs, against the account's cash: a thin bar under the
/// parts line, green when the cash covers it and amber when it does not. Hidden when there is no
/// open sold put or the statement states no cash: an absent comparison is not a bar of nothing.
fn assignment(ui: &mut Ui, report: &ParsedPositions, cash: CashContext) {
    let summary = derive::assignment_summary(report, cash);
    if summary.puts == 0 {
        return;
    }
    let Some(available) = summary.cash else {
        return;
    };
    let Some(nav) = cash.nav else {
        return;
    };
    let fraction = derive::assignment_fraction(summary.total, available);
    let colour = assignment_colour(&summary, available);
    let line = assignment_line(&summary, available, &nav.currency);
    ui.add_space(8.0);
    ui.add(egui::Label::new(kit::text(line, size::CAPTION + 0.5, kit::REGULAR, colour)).wrap());
    ui.add_space(3.0);
    bar::progress(ui, fraction, colour);
}

/// The bar's colour: green when the cash covers every put that could be converted, amber when it is
/// short or when some put has no rate and the total is therefore incomplete.
fn assignment_colour(summary: &AssignmentSummary, available: f64) -> egui::Color32 {
    if summary.total > available + 1e-9 || summary.unconverted > 0 {
        kit::ORANGE
    } else {
        theme::UP
    }
}

/// The bar's label, in the account's currency: what the open sold puts' assignment needs, the cash
/// it is compared with, its share of it, the shortfall when there is one and the puts no rate could
/// convert. Each wording is one message, so a language can put the clauses in its own order.
fn assignment_line(summary: &AssignmentSummary, available: f64, currency: &str) -> String {
    let need = format::amount(summary.total, currency);
    let cash = format::amount(available, currency);
    let percent = whole_percent(derive::assignment_fraction(summary.total, available));
    let short = summary.total > available + 1e-9;
    let unconverted = (summary.unconverted > 0).then(|| {
        tr_n!(
            summary.unconverted,
            "{count} not converted",
            "{count} not converted"
        )
    });
    match (short, unconverted) {
        (false, None) => tr!(
            "Assignment cash {need} of {available} cash · {percent}",
            need = need,
            available = cash,
            percent = percent
        ),
        (true, None) => tr!(
            "Assignment cash {need} of {available} cash · {percent} · short {shortfall}",
            need = need,
            available = cash,
            percent = percent,
            shortfall = format::amount(summary.total - available, currency)
        ),
        (false, Some(unconverted)) => tr!(
            "Assignment cash {need} of {available} cash · {percent} · {unconverted}",
            need = need,
            available = cash,
            percent = percent,
            unconverted = unconverted
        ),
        (true, Some(unconverted)) => tr!(
            "Assignment cash {need} of {available} cash · {percent} · short {shortfall} · \
             {unconverted}",
            need = need,
            available = cash,
            percent = percent,
            shortfall = format::amount(summary.total - available, currency),
            unconverted = unconverted
        ),
    }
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

/// How old the statement is and what it lists: the read time on its own line — amber once it is
/// more than a week old — the rows no chart takes, then the counts the cockpit leads with.
fn context(ui: &mut Ui, report: &ParsedPositions, read_at: Option<i64>, now_ms: i64) {
    if let Some(read_at) = read_at {
        let stale = derive::days_between(read_at, now_ms) > 7;
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(kit::text(
                tr!("read {when}", when = relative_time(now_ms, read_at)),
                size::CAPTION + 0.5,
                kit::REGULAR,
                if stale {
                    kit::ORANGE
                } else {
                    theme::text_secondary()
                },
            ))
            .wrap(),
        );
        if stale {
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(kit::text(
                    tr!("Last read on {date}.", date = date_text(read_at)),
                    size::CAPTION + 0.5,
                    kit::REGULAR,
                    kit::ORANGE,
                ))
                .wrap(),
            );
        }
    }
    let rows = report.skipped.len() + report.unreadable;
    if rows > 0 {
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(kit::text(
                tr_n!(
                    rows,
                    "{count} row is not charted",
                    "{count} rows are not charted"
                ),
                size::CAPTION + 0.5,
                kit::REGULAR,
                if report.unreadable > 0 {
                    kit::ORANGE
                } else {
                    theme::text_secondary()
                },
            ))
            .wrap(),
        );
    }
    let counts = derive::counts(report, now_ms);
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

/// The year-to-date figure beside the account value: the change from the summary's baseline in
/// both percent and money, coloured by its sign. `YTD —` when the statement has no baseline.
fn ytd_line(ytd: Option<&YearToDate>) -> (String, egui::Color32) {
    let Some(ytd) = ytd else {
        return (tr!("YTD —").to_owned(), theme::text_tertiary());
    };
    let money = ytd.to_total - ytd.from_total;
    let amount = signed_money(money, &ytd.currency);
    let colour = match money.partial_cmp(&0.0) {
        Some(std::cmp::Ordering::Greater) => theme::UP,
        Some(std::cmp::Ordering::Less) => theme::DOWN,
        _ => theme::text_primary(),
    };
    if ytd.from_total.abs() < 1e-9 {
        return (tr!("YTD {amount}", amount = amount), colour);
    }
    let percent = money / ytd.from_total.abs() * 100.0;
    (
        tr!(
            "YTD {percent} ({amount})",
            percent = signed_percent(percent),
            amount = amount
        ),
        colour,
    )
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
            fx_rate_to_base: None,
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
        let cash = CashContext::new(
            snapshot
                .positions
                .as_ref()
                .and_then(|report| report.nav.as_ref()),
            snapshot.nav_usd.as_ref().map(|usd| usd.rate),
        );
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                card(ui, snapshot, cash, now);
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

    /// The year to date stands beside the value, in both percent and money, coloured by its sign.
    #[test]
    fn the_year_to_date_stands_beside_the_account_value() {
        let mut snapshot = snapshot(Some(nav()), None, true);
        let mut report = (**snapshot.positions.as_ref().expect("a statement")).clone();
        report.year_to_date = Some(YearToDate {
            account: "U17754834".to_owned(),
            currency: "EUR".to_owned(),
            from_total: 76_596.0,
            from_date: degenview_market_core::calendar::parse_iso8601("2026-01-02T00:00:00Z")
                .expect("a day"),
            to_total: 86_127.711_446_018,
            to_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                .expect("a day"),
        });
        snapshot.positions = Some(Arc::new(report));
        let words = Screen::words(&draw(&snapshot));
        assert!(
            words.iter().any(|word| word == "YTD +12.4% (+€9,531.71)"),
            "{words:?}"
        );
    }

    /// A statement with no baseline says it has none rather than inventing a year to date.
    #[test]
    fn without_a_baseline_the_year_to_date_is_a_dash() {
        let words = Screen::words(&draw(&snapshot(Some(nav()), None, true)));
        assert!(words.iter().any(|word| word == "YTD —"), "{words:?}");
    }

    /// A statement read more than a week ago is an amber line in the account header.
    #[test]
    fn a_stale_statement_is_amber_in_the_account_header() {
        let mut snapshot = snapshot(Some(nav()), None, true);
        snapshot.read_at = Some(1_796_169_600_000 - 9 * 86_400_000);
        let words = Screen::words(&draw(&snapshot));
        assert!(
            words.iter().any(|word| word.starts_with("read ")),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word.starts_with("Last read on ")),
            "{words:?}"
        );
    }

    /// The rows no chart takes are counted in the header, and their list stays at the foot.
    #[test]
    fn the_rows_without_a_chart_are_counted_in_the_header() {
        let mut snapshot = snapshot(Some(nav()), None, true);
        let mut report = (**snapshot.positions.as_ref().expect("a statement")).clone();
        report.skipped.push(degenview_broker_core::Skipped {
            symbol: "EUR.USD".to_owned(),
            category: AssetCategory::Other("CASH".to_owned()),
            reason: degenview_broker_core::SkipReason::NotAChartable,
        });
        snapshot.positions = Some(Arc::new(report));
        let words = Screen::words(&draw(&snapshot));
        assert!(
            words.iter().any(|word| word == "1 row is not charted"),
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

    /// A sold put in the statement's report, in the account's own currency unless told otherwise.
    fn sold_put(
        underlying: &str,
        strike: f64,
        contracts: f64,
        currency: &str,
        fx_rate_to_base: Option<f64>,
    ) -> degenview_broker_core::SoldOption {
        use degenview_broker_core::OptionRight;
        degenview_broker_core::SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!("{underlying:<6}270115P{:08.0}", strike * 1000.0),
            conid: None,
            right: OptionRight::Put,
            strike,
            expiry_ms: degenview_market_core::market::session::local_instant(
                degenview_market_core::calendar::days_from_civil(2027, 1, 15),
                degenview_market_core::market::session::OPEN_MS,
            ),
            contracts,
            premium: 1.0,
            currency: currency.to_owned(),
            fx_rate_to_base,
            mark_price: None,
            sold_at_ms: None,
            closed_at_ms: None,
            bought_back: None,
        }
    }

    fn report_with(
        options: Vec<degenview_broker_core::SoldOption>,
        cash: Option<f64>,
    ) -> IbkrSnapshot {
        let mut account = nav();
        account.cash = cash;
        let mut snapshot = snapshot(Some(account), None, true);
        let mut report = (**snapshot.positions.as_ref().expect("a statement")).clone();
        report.options = options;
        snapshot.positions = Some(Arc::new(report));
        snapshot
    }

    /// The account card's assignment bar says what every open sold put needs of the cash, in the
    /// account's currency, and turns amber when the cash does not reach it.
    #[test]
    fn the_account_card_states_the_cash_all_sold_puts_need() {
        let snapshot = report_with(
            vec![
                sold_put("NU", 18.0, 2.0, "EUR", None),
                sold_put("SOFI", 16.0, 1.0, "EUR", None),
            ],
            Some(24_915.03),
        );
        let words = Screen::words(&draw(&snapshot));
        assert!(
            words
                .iter()
                .any(|word| word == "Assignment cash €5,200.00 of €24,915.03 cash · 21%"),
            "{words:?}"
        );

        let short = report_with(
            vec![
                sold_put("NU", 18.0, 2.0, "EUR", None),
                sold_put("SOFI", 16.0, 1.0, "EUR", None),
            ],
            Some(3_000.0),
        );
        let words = Screen::words(&draw(&short));
        assert!(
            words.iter().any(|word| word
                == "Assignment cash €5,200.00 of €3,000.00 cash · 100% · short €2,200.00"),
            "{words:?}"
        );
    }

    /// A USD put in a EUR account is converted with the statement's own rate before it joins the
    /// total; one no rate can convert is counted, and the line says so.
    #[test]
    fn a_converted_put_joins_the_total_and_an_unconverted_one_is_counted() {
        let snapshot = report_with(
            vec![
                sold_put("NU", 18.0, 1.0, "EUR", None),
                sold_put("ORCL", 20.0, 1.0, "USD", Some(0.9)),
                sold_put("SAP", 10.0, 1.0, "GBP", None),
            ],
            Some(10_000.0),
        );
        let words = Screen::words(&draw(&snapshot));
        assert!(
            words.iter().any(|word| word
                == "Assignment cash €3,600.00 of €10,000.00 cash · 36% · 1 not converted"),
            "{words:?}"
        );
    }

    /// No open sold put, or no cash stated, hides the bar rather than drawing an empty comparison.
    #[test]
    fn the_assignment_bar_is_hidden_without_puts_or_cash() {
        let no_puts = snapshot(Some(nav()), None, true);
        let words = Screen::words(&draw(&no_puts));
        assert!(
            !words.iter().any(|word| word.starts_with("Assignment cash")),
            "{words:?}"
        );

        let no_cash = report_with(vec![sold_put("NU", 18.0, 1.0, "EUR", None)], None);
        let words = Screen::words(&draw(&no_cash));
        assert!(
            !words.iter().any(|word| word.starts_with("Assignment cash")),
            "{words:?}"
        );
    }

    /// The bar's label and colour for covered, short, zero and negative cash: a need against no cash
    /// fills the bar and is short by the whole need.
    #[test]
    fn the_assignment_bar_reads_covered_and_short() {
        let summary = AssignmentSummary {
            total: 2_000.0,
            puts: 1,
            unconverted: 0,
            cash: Some(25_000.0),
        };
        assert!((derive::assignment_fraction(summary.total, 25_000.0) - 0.08).abs() < 1e-9);
        assert_eq!(assignment_colour(&summary, 25_000.0), theme::UP);
        assert_eq!(
            assignment_line(&summary, 25_000.0, "USD"),
            "Assignment cash $2,000.00 of $25,000.00 cash · 8%"
        );

        let short = AssignmentSummary {
            total: 2_000.0,
            ..summary
        };
        assert_eq!(assignment_colour(&short, 1_000.0), kit::ORANGE);
        assert_eq!(
            assignment_line(&short, 1_000.0, "USD"),
            "Assignment cash $2,000.00 of $1,000.00 cash · 100% · short $1,000.00"
        );
        assert_eq!(
            assignment_line(&short, 0.0, "USD"),
            "Assignment cash $2,000.00 of $0.00 cash · 100% · short $2,000.00"
        );
        assert_eq!(
            assignment_line(&short, -500.0, "USD"),
            "Assignment cash $2,000.00 of -$500.00 cash · 100% · short $2,500.00"
        );
        assert_eq!(derive::assignment_fraction(2_000.0, 0.0), 1.0);
        assert_eq!(derive::assignment_fraction(2_000.0, -500.0), 1.0);

        let unconverted = AssignmentSummary {
            total: 2_000.0,
            puts: 2,
            unconverted: 1,
            cash: Some(25_000.0),
        };
        assert_eq!(assignment_colour(&unconverted, 25_000.0), kit::ORANGE);
        assert!(
            assignment_line(&unconverted, 25_000.0, "USD").ends_with("· 1 not converted"),
            "{}",
            assignment_line(&unconverted, 25_000.0, "USD")
        );
    }
}
