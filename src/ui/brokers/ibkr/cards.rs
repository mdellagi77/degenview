//! The holdings as two dashboards: the shares, one card per stock holding, and the options, one
//! card per leg. A card says what the page carries — quantity, cost, the latest price, value, the
//! gain or loss at that price and what covers an option sold. The latest price is the app's live
//! quote, then the option chain's, then the statement's mark, which is marked stale. An option card
//! also states its delta, gamma, theta and vega when its chain's implied volatility is known. The
//! risk a person has to see first comes first by default: an option about to expire,
//! one in the money or near its strike, a sold put whose assignment the cash does not cover; a share
//! group a quarter of the account or more. The options' sort can instead read the contract's own
//! date, soonest first.
//!
//! No card mixes shares with options, and the two dashboards lay out independently in two columns
//! once the page is wide enough for a readable card each.

use super::bar;
use super::derive::{
    self, Advice, CashContext, Coverage, MarketPrices, Moneyness, OptionLeg, PriceSource, ShareCard,
};
use super::text::{self, money, price, shares, signed_percent, whole_percent};
use crate::format;
use crate::i18n::{datetime, join_list, tr, tr_c, tr_n};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, OptionRight, ParsedPositions};
use degenview_market_core::calendar::civil_from_days;
use eframe::egui::{self, Ui};

/// The usable width at which the cards get three columns.
const THREE_COLUMN_MIN_WIDTH: f32 = 1620.0;
/// The usable width at which the cards get two columns.
const TWO_COLUMN_MIN_WIDTH: f32 = 900.0;
/// The gap between the columns and between two cards above each other.
const CARD_GAP: f32 = 10.0;

/// The shares dashboard: one card per stock holding, risk-first.
pub(super) fn shares_section(
    ui: &mut Ui,
    report: &ParsedPositions,
    nav: Option<&Nav>,
    filter: &str,
    market: &MarketPrices,
    stale_tip: &str,
) {
    let cards = derive::share_cards(report, &market.tickers, &market.chain_tickers);
    if cards.is_empty() {
        return;
    }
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
        share_card(ui, card, nav, stale_tip);
    });
}

/// The order the option dashboards put their cards in: the risk a person has to see first, or the
/// contract expiring soonest.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum OptionOrder {
    #[default]
    RiskFirst,
    SoonestExpiry,
    ActionFirst,
}

impl OptionOrder {
    fn label(self) -> &'static str {
        match self {
            Self::RiskFirst => tr!("Risk first"),
            Self::SoonestExpiry => tr!("Soonest expiry"),
            Self::ActionFirst => tr!("Action first"),
        }
    }

    fn from_index(index: usize) -> Self {
        match index {
            1 => Self::SoonestExpiry,
            2 => Self::ActionFirst,
            _ => Self::RiskFirst,
        }
    }

    /// Orders one group of legs by this choice. Risk-first keeps the rank the page raises first;
    /// soonest-expiry reads the contract's own date, then the ticker, strike and right; action-first
    /// raises the legs the playbook speaks about.
    fn sort(self, legs: &mut [&OptionLeg]) {
        match self {
            Self::RiskFirst => sort_risk_first(legs),
            Self::SoonestExpiry => sort_soonest_expiry(legs),
            Self::ActionFirst => sort_action_first(legs),
        }
    }
}

/// The options dashboard: the top-level heading, then the contracts the account sold and the ones it
/// bought as two labelled groups, each ordered by the chosen sort. Options never share a card with
/// the shares under them, and a card is on one side or the other.
pub(super) fn options_section(
    ui: &mut Ui,
    report: &ParsedPositions,
    cash: CashContext,
    now_ms: i64,
    implied_vols: &std::collections::HashMap<String, f64>,
    market: &MarketPrices,
    filter: &str,
    order: &mut OptionOrder,
    stale_tip: &str,
) {
    let legs = derive::option_legs(report, cash, now_ms, implied_vols, market);
    if legs.is_empty() {
        return;
    }
    options_heading(ui, order);
    let query = filter.trim().to_lowercase();
    let matching: Vec<&OptionLeg> = legs
        .iter()
        .filter(|leg| query.is_empty() || leg.underlying.to_lowercase().contains(&query))
        .collect();
    if matching.is_empty() {
        note(
            ui,
            tr!("No option matches “{filter}”.", filter = filter.trim()),
        );
        return;
    }
    advice_summary(ui, &matching);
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
        sold_puts_assignment(ui, report, cash);
        order.sort(&mut sold);
        layout(ui, &sold, |ui, leg| option_card(ui, leg, stale_tip));
        drew = true;
    }
    if !bought.is_empty() {
        if drew {
            ui.add_space(18.0);
        }
        group_title(ui, tr!("Bought options"));
        order.sort(&mut bought);
        layout(ui, &bought, |ui, leg| option_card(ui, leg, stale_tip));
    }
    note(
        ui,
        tr!("Live quotes come first; the option chain follows, and the statement's mark is the last resort, marked stale.")
            .to_owned(),
    );
    note(
        ui,
        tr!("Greeks use the option chain's implied volatility; delta, gamma and vega are per share, theta per contract, on the side held.")
            .to_owned(),
    );
    note(
        ui,
        tr!("Close suggestions use the latest option price; a statement mark is marked stale, and the playbook is advisory and places no order.")
            .to_owned(),
    );
}

/// The dashboard's heading, with the sort picker on its right. The control's words are fixed, so
/// its trigger is fitted to them rather than guessed.
fn options_heading(ui: &mut Ui, order: &mut OptionOrder) {
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(kit::text(
                tr!("Options"),
                15.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.label(kit::text(
                tr!("One card per option leg, sold and bought apart."),
                11.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let labels = [
                OptionOrder::RiskFirst.label(),
                OptionOrder::SoonestExpiry.label(),
                OptionOrder::ActionFirst.label(),
            ];
            let labels: Vec<String> = labels.iter().map(|label| (*label).to_owned()).collect();
            let selected = match *order {
                OptionOrder::RiskFirst => 0,
                OptionOrder::SoonestExpiry => 1,
                OptionOrder::ActionFirst => 2,
            };
            if let Some(index) = kit::menu_picker_fitted(ui, 96.0, &labels, selected, true) {
                *order = OptionOrder::from_index(index);
            }
        });
    });
    ui.add_space(8.0);
}

/// The assignment cash every open sold put needs, against the account's cash: one summary above the
/// sold cards, green when the cash covers them and amber when it is short or a put has no rate.
/// Hidden when there is no open sold put or the statement states no cash.
fn sold_puts_assignment(ui: &mut Ui, report: &ParsedPositions, cash: CashContext) {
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
    let colour = summary_colour(&summary, available);
    let line = summary_line(&summary, available, &nav.currency);
    ui.add(egui::Label::new(kit::text(line, size::CAPTION + 0.5, kit::REGULAR, colour)).wrap());
    ui.add_space(3.0);
    bar::progress(ui, fraction, colour);
    ui.add_space(10.0);
}

/// The summary bar's colour: green when the cash covers every put that could be converted, amber
/// when it is short or when some put has no rate and the total is therefore incomplete.
fn summary_colour(summary: &derive::AssignmentSummary, available: f64) -> egui::Color32 {
    if summary.total > available + 1e-9 || summary.unconverted > 0 {
        kit::ORANGE
    } else {
        theme::up()
    }
}

/// The summary's label, in the account's currency: what the open sold puts' assignment needs, the
/// cash it is compared with, its share of it, the shortfall when there is one and the puts no rate
/// could convert. Each wording is one message, so a language can put the clauses in its own order.
fn summary_line(summary: &derive::AssignmentSummary, available: f64, currency: &str) -> String {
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

/// How many of the cards drawn say to close or roll, as one line above the groups: `2 to close ·
/// 1 to roll`, each on its own badge and only when there is one.
fn advice_summary(ui: &mut Ui, legs: &[&OptionLeg]) {
    let close = legs
        .iter()
        .filter(|leg| matches!(leg.advice, Some(Advice::Close { .. })))
        .count();
    let roll = legs
        .iter()
        .filter(|leg| matches!(leg.advice, Some(Advice::Roll { .. })))
        .count();
    if close == 0 && roll == 0 {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if close > 0 {
            let label = tr_n!(close, "{count} to close", "{count} to close");
            kit::status_badge(ui, &label, kit::Tone::Good);
        }
        if roll > 0 {
            let label = tr_n!(roll, "{count} to roll", "{count} to roll");
            kit::status_badge(ui, &label, kit::Tone::Warning);
        }
    });
    ui.add_space(8.0);
}

/// The playbook's suggestion for one sold leg: a Close or Roll badge and why. A close's tooltip
/// says which price its captured premium reads.
fn advice_line(ui: &mut Ui, advice: Advice, source: Option<PriceSource>, stale_tip: &str) {
    let (label, tone) = match advice {
        Advice::Close { .. } => (tr_c!("option action", "Close"), kit::Tone::Good),
        Advice::Roll { .. } => (tr!("Roll"), kit::Tone::Warning),
    };
    let reason = match advice {
        Advice::Close {
            captured,
            early: Some(elapsed),
        } => tr!(
            "{percent} captured in the first {elapsed} of the trade",
            percent = text::captured_percent(captured),
            elapsed = text::captured_percent(elapsed)
        ),
        Advice::Close {
            captured,
            early: None,
        } => tr!(
            "{percent} of the premium captured",
            percent = text::captured_percent(captured)
        ),
        Advice::Roll { delta, days } => tr_n!(
            days,
            "Delta {delta} with {count} day left",
            "Delta {delta} with {count} days left",
            delta = text::greek(delta, 3)
        ),
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        kit::status_badge(ui, label, tone);
        let response = ui.add(
            egui::Label::new(kit::text(
                reason,
                size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
        if matches!(advice, Advice::Close { .. }) {
            let tip = match source {
                Some(PriceSource::Live) => tr!("From the latest option quote."),
                Some(PriceSource::Chain) => tr!("From the option chain's last trade."),
                Some(PriceSource::Statement) => stale_tip,
                None => stale_tip,
            };
            response.on_hover_text(tip);
        }
    });
}

/// The legs riskiest first: soonest expiry, then moneyness, then a sold put whose cash does not cover
/// it. Each group is ordered on its own.
fn sort_risk_first(legs: &mut [&OptionLeg]) {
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

/// The legs by the contract's own date, then the ticker, strike and right: the order a person reads
/// a chain in when they want what expires first rather than what is riskiest.
fn sort_soonest_expiry(legs: &mut [&OptionLeg]) {
    legs.sort_by(|a, b| {
        a.expiry_ms()
            .cmp(&b.expiry_ms())
            .then_with(|| {
                a.underlying
                    .to_uppercase()
                    .cmp(&b.underlying.to_uppercase())
            })
            .then_with(|| a.contract.strike.total_cmp(&b.contract.strike))
            .then_with(|| right_rank(a.contract.right).cmp(&right_rank(b.contract.right)))
    });
}

/// Where a right falls in the soonest-expiry tie-break: calls before puts, as a chain lists them.
fn right_rank(right: OptionRight) -> u8 {
    match right {
        OptionRight::Call => 0,
        OptionRight::Put => 1,
    }
}

/// The legs the playbook speaks about first, closes before rolls, then the risk-first order.
fn sort_action_first(legs: &mut [&OptionLeg]) {
    legs.sort_by(|a, b| {
        advice_rank(a)
            .cmp(&advice_rank(b))
            .then_with(|| option_rank(a).cmp(&option_rank(b)))
            .then_with(|| a.expiry_ms().cmp(&b.expiry_ms()))
            .then_with(|| {
                a.underlying
                    .to_uppercase()
                    .cmp(&b.underlying.to_uppercase())
            })
            .then_with(|| a.contract.strike.total_cmp(&b.contract.strike))
    });
}

/// Where a leg falls in the action-first order: a close, then a roll, then a leg with no advice.
fn advice_rank(leg: &OptionLeg) -> u8 {
    match leg.advice {
        Some(Advice::Close { .. }) => 0,
        Some(Advice::Roll { .. }) => 1,
        None => 2,
    }
}

/// Draws `items` in three columns on a wide page, two on a middling one and one on a narrow one,
/// keeping their order.
fn layout<T>(ui: &mut Ui, items: &[T], mut card: impl FnMut(&mut Ui, &T)) {
    let columns = columns_for(ui.available_width());
    if columns > 1 {
        ui.spacing_mut().item_spacing.x = CARD_GAP;
        ui.columns(columns, |strips| {
            for (index, item) in items.iter().enumerate() {
                let column = &mut strips[index % columns];
                if index >= columns {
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

/// The columns a page of `width` holds: three when there is room for a readable card each, two
/// when there is room for two, one when there is not.
fn columns_for(width: f32) -> usize {
    if width >= THREE_COLUMN_MIN_WIDTH {
        3
    } else if width >= TWO_COLUMN_MIN_WIDTH {
        2
    } else {
        1
    }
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
/// not cover, then the rest. A leg in the money inside the band still counts as in the money here,
/// where the badge says **Near the strike**. Expiry breaks a tie, then the ticker.
fn option_rank(leg: &OptionLeg) -> u8 {
    if leg.expires_within_week() {
        return 0;
    }
    if leg.intrinsic.is_some() {
        return 1;
    }
    match leg.moneyness {
        Some(Moneyness::Near) => 2,
        _ if leg.coverage.is_some_and(Coverage::is_short) => 3,
        _ => 4,
    }
}

/// One underlying's shares.
fn share_card(ui: &mut Ui, card: &ShareCard, nav: Option<&Nav>, stale_tip: &str) {
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        heading(ui, card, stale_tip);
        states(ui, card);
        figures(ui, card, nav);
    });
}

/// The ticker and what it is, with the latest last price on the right: the price leads the card
/// rather than sitting among the supporting figures.
fn heading(ui: &mut Ui, card: &ShareCard, stale_tip: &str) {
    // The price must start on the ticker's line, as the option card's price does; a centered
    // horizontal row pushed it down by the company line's height.
    ui.horizontal_top(|ui| {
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
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                last_price_header(
                    ui,
                    card.last_price(),
                    card.currency().unwrap_or_default(),
                    card.price_source(),
                    stale_tip,
                );
            },
        );
    });
}

/// The last price block both card headers carry: the latest price above a **Last price** caption,
/// with a **Stale** badge when only the statement's mark carries it. The tooltip says where the
/// price comes from on the amount and on its caption.
fn last_price_header(
    ui: &mut Ui,
    last_price: Option<f64>,
    currency: &str,
    source: Option<PriceSource>,
    stale_tip: &str,
) {
    let tooltip = last_price_tooltip(source, stale_tip);
    let response = match last_price {
        Some(last) => ui.label(kit::text(
            &price(last, currency),
            size::BODY + 1.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        )),
        None => ui.label(kit::text(
            "—",
            size::BODY + 1.0,
            kit::SEMIBOLD,
            theme::text_tertiary(),
        )),
    };
    response.on_hover_text(tooltip);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(kit::text(
            tr!("Last price"),
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .on_hover_text(tooltip);
        if source == Some(PriceSource::Statement) {
            kit::status_badge(ui, tr!("Stale"), kit::Tone::Warning);
        }
    });
}

/// What the header price says: the app's quote, the chain's last trade, or the statement's mark.
fn last_price_tooltip(source: Option<PriceSource>, stale_tip: &str) -> &str {
    match source {
        Some(PriceSource::Live) => tr!("From the latest quote."),
        Some(PriceSource::Chain) => tr!("From the option chain's price."),
        Some(PriceSource::Statement) => stale_tip,
        None => tr!("No quote, chain price or statement mark."),
    }
}

/// What a person has to see about the shares before the figures: no source has a price to value
/// them at. The weight is said once, in the value row, rather than repeated as a note.
fn states(ui: &mut Ui, card: &ShareCard) {
    if !card.has_last_price() {
        note_colour(
            ui,
            tr!("No quote or statement mark, so its P&L is left out.").to_owned(),
            kit::ORANGE,
        );
        ui.add_space(2.0);
    }
}

/// The shares' figures: value is the card's headline, with its gain or loss at the statement's last
/// price beside it and the group's share of the portfolio on the right; the quantity, average cost
/// and total cost support it underneath. A group at a quarter of the account or more says so in
/// amber.
fn figures(ui: &mut Ui, card: &ShareCard, nav: Option<&Nav>) {
    let currency = card.currency();
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(kit::text(
                tr!("Value"),
                size::CAPTION,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            let value = card.value().zip(currency).map_or_else(
                || "—".to_owned(),
                |(value, currency)| format::amount(value, currency),
            );
            ui.label(kit::text(
                &value,
                size::TITLE2,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
        });
        ui.add_space(18.0);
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
            Some(value) if value > 0.0 => theme::up(),
            Some(value) if value < 0.0 => theme::down(),
            _ => theme::text_primary(),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(kit::text(
                tr!("P&L at last price"),
                size::CAPTION,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            ui.label(kit::text(&text, size::BODY + 1.0, kit::SEMIBOLD, colour));
        });
        if let Some(weight) = card.weight(nav) {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 0.0),
                egui::Layout::top_down(egui::Align::Max),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(kit::text(
                        tr!("% of portfolio"),
                        size::CAPTION,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ));
                    let colour = if weight >= 0.25 {
                        kit::ORANGE
                    } else {
                        theme::text_primary()
                    };
                    ui.label(kit::text(
                        &whole_percent(weight),
                        size::BODY + 1.0,
                        kit::SEMIBOLD,
                        colour,
                    ));
                },
            );
        }
    });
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
                tr!("Average cost"),
                &price(basis.0, basis.1),
                theme::text_primary(),
            );
        }
        if let Some(total) = card.cost_money().zip(currency) {
            stat(
                ui,
                tr!("Total cost"),
                &price(total.0, total.1),
                theme::text_primary(),
            );
        }
    });
}

/// The room every band of an option card keeps above and below its content.
const BAND_PAD: f32 = 14.0;
/// The gap between a band's cells, with the hairline rule in the middle.
const BAND_GAP: f32 = 14.0;
/// The room a cell keeps between its left edge and its words, away from the rule before it.
const CELL_INSET: f32 = 6.0;
/// The gap between two greek columns, with their hairline rule in the middle.
const GREEK_GAP: f32 = 14.0;
/// The colour between the amber and red a high delta wears: a warm orange-red.
const ORANGE_RED: egui::Color32 = egui::Color32::from_rgb(250, 115, 43);
/// The size of a figure in the money band: the price, the P&L, the assignment and the break-even.
const FIGURE_SIZE: f32 = size::TITLE2 + 1.0;
/// The height of the expiry tile's date strip, and the tile's corner radius.
const TILE_STRIP: f32 = 24.0;
const TILE_RADIUS: u8 = 8;

/// One option leg as bands stacked in a card: what it is and where the stock stands; one well of
/// money — the option's price, the open P&L, what an assignment would take or deliver and the
/// break-even; the intrinsic value while it is in the money; and the four greeks. A bought leg has
/// no assignment or break-even.
fn option_card(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    kit::card_frame(false).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        option_head(ui, leg, stale_tip);
        kit::divider(ui);
        figures_band(ui, leg, stale_tip);
        if leg.advice.is_some() {
            kit::divider(ui);
            advice_band(ui, leg, stale_tip);
        }
        kit::divider(ui);
        greeks_band(ui, leg);
    });
}

/// The card's head: the ticker large with the stock's price under it, the contract's own name led
/// by how many contracts are held — `3 × Short $100 put` — with whether it stands in or out of the
/// money under it, and the expiry as a tile on the right with the days it has left.
fn option_head(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    ui.horizontal_top(|ui| {
        let ticker = ui
            .vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(kit::text(
                    &leg.underlying,
                    size::TITLE2 + 7.0,
                    kit::BOLD,
                    theme::text_primary(),
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (text, colour) = match leg.underlying_price {
                        Some(last) => (price(last, &leg.currency), theme::text_primary()),
                        None => ("—".to_owned(), theme::text_tertiary()),
                    };
                    ui.label(kit::text(&text, size::BODY + 4.0, kit::SEMIBOLD, colour))
                        .on_hover_text(last_price_tooltip(leg.underlying_source, stale_tip));
                    if leg.underlying_source == Some(PriceSource::Statement) {
                        kit::status_badge(ui, tr!("Stale"), kit::Tone::Warning);
                    }
                });
            })
            .response
            .rect;
        ui.add_space(12.0);
        vertical_rule(ui, ticker.height());
        ui.add_space(12.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(kit::text(
                contract_heading(leg),
                size::TITLE2,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.add_space(6.0);
            moneyness(ui, leg);
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| expiry_tile(ui, leg),
        );
    });
    ui.add_space(BAND_PAD);
}

/// What the contract is in the card's head, with the contracts held leading it: `3 × Short $15
/// call`.
fn contract_heading(leg: &OptionLeg) -> String {
    tr!(
        "{count} × {contract}",
        count = leg.contracts.round() as u64,
        contract = contract_title(leg)
    )
}

/// What the contract is, as an option trader says it: `Short $100 put`.
fn contract_title(leg: &OptionLeg) -> String {
    let strike = text::strike_money(leg.contract.strike, &leg.currency);
    match (leg.is_sold(), leg.contract.right) {
        (true, OptionRight::Call) => tr!("Short {strike} call", strike = strike),
        (true, OptionRight::Put) => tr!("Short {strike} put", strike = strike),
        (false, OptionRight::Call) => tr!("Long {strike} call", strike = strike),
        (false, OptionRight::Put) => tr!("Long {strike} put", strike = strike),
    }
}

/// The expiry tile at the card's top right: the day across a strip, then the days left under the
/// number, both sized to the words the language in use writes.
fn expiry_tile(ui: &mut Ui, leg: &OptionLeg) {
    let (year, month, day) = civil_from_days(leg.expiry_day());
    let date = kit::galley(
        ui,
        &datetime::date(year, month, day),
        size::CALLOUT,
        kit::MEDIUM,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let caption = kit::galley(
        ui,
        tr!("days left"),
        size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let number = kit::galley(
        ui,
        &leg.days.max(0).to_string(),
        size::TITLE2,
        kit::BOLD,
        text::expiry_colour(leg.days),
        f32::INFINITY,
    );
    let width = (date.size().x.max(caption.size().x) + 20.0).max(78.0);
    let height = TILE_STRIP + 8.0 + number.size().y + 2.0 + caption.size().y + 8.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(TILE_RADIUS),
        egui::Stroke::new(1.0, theme::card_border(false)),
        egui::StrokeKind::Inside,
    );
    let strip = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), TILE_STRIP));
    painter.rect_filled(
        strip,
        egui::CornerRadius {
            nw: TILE_RADIUS,
            ne: TILE_RADIUS,
            sw: 0,
            se: 0,
        },
        theme::well_fill(),
    );
    painter.hline(
        strip.x_range(),
        strip.bottom(),
        egui::Stroke::new(1.0, theme::card_border(false)),
    );
    painter.galley(
        egui::pos2(
            rect.center().x - date.size().x / 2.0,
            strip.center().y - date.size().y / 2.0,
        ),
        date,
        theme::text_secondary(),
    );
    let number_top = strip.bottom() + 8.0;
    let caption_top = number_top + number.size().y + 2.0;
    painter.galley(
        egui::pos2(rect.center().x - number.size().x / 2.0, number_top),
        number,
        theme::text_primary(),
    );
    painter.galley(
        egui::pos2(rect.center().x - caption.size().x / 2.0, caption_top),
        caption,
        theme::text_secondary(),
    );
}

/// The one well that states the money: the option's own price with its P&L under it, what an
/// assignment would take or deliver, the break-even, and — while the option is in the money — its
/// intrinsic value per contract. A bought leg has the price, its cost basis and the intrinsic.
fn figures_band(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    ui.add_space(BAND_PAD);
    let width = ui.available_width();
    let frame = egui::Frame::new()
        .fill(theme::well_fill())
        .corner_radius(TILE_RADIUS)
        .inner_margin(egui::Margin::symmetric(14, 12));
    frame.show(ui, |ui| {
        ui.set_width((width - 28.0).max(0.0));
        let sold = leg.is_sold();
        let has_intrinsic = leg.intrinsic.is_some();
        let shares: &[f32] = match (sold, has_intrinsic) {
            (true, true) => &[1.2, 1.12, 0.75, 0.93],
            (true, false) => &[1.5, 1.35, 0.85],
            (false, true) => &[1.2, 1.0, 1.1],
            (false, false) => &[1.2, 1.0],
        };
        let cells = shares.len();
        let usable = (ui.available_width() - BAND_GAP * (cells - 1) as f32).max(0.0);
        let total: f32 = shares.iter().sum();
        let column = |index: usize| usable * shares[index] / total;
        let start = ui.cursor().min.x;
        let mut rects = Vec::new();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            rects.push(band_cell(ui, column(0), |ui| {
                price_block(ui, leg, stale_tip)
            }));
            ui.add_space(BAND_GAP);
            if sold {
                rects.push(band_cell_inset(ui, column(1), |ui| {
                    assignment_block(ui, leg)
                }));
                ui.add_space(BAND_GAP);
                if has_intrinsic {
                    rects.push(band_cell_inset(ui, column(2), |ui| {
                        breakeven_block(ui, leg)
                    }));
                    ui.add_space(BAND_GAP);
                    rects.push(band_cell_end(ui, column(3), |ui| intrinsic_block(ui, leg)));
                } else {
                    rects.push(band_cell_end(ui, column(2), |ui| breakeven_block(ui, leg)));
                }
            } else if has_intrinsic {
                rects.push(band_cell_inset(ui, column(1), |ui| basis_block(ui, leg)));
                ui.add_space(BAND_GAP);
                rects.push(band_cell_end(ui, column(2), |ui| intrinsic_block(ui, leg)));
            } else {
                rects.push(band_cell_end(ui, column(1), |ui| basis_block(ui, leg)));
            }
        });
        let top = rects.iter().map(|rect| rect.top()).reduce(f32::min);
        let bottom = rects.iter().map(|rect| rect.bottom()).reduce(f32::max);
        if let (Some(top), Some(bottom)) = (top, bottom) {
            let mut x = start;
            for index in 0..cells {
                x += column(index);
                if index + 1 < cells {
                    let rule = x + BAND_GAP / 2.0;
                    ui.painter()
                        .vline(rule, top..=bottom, egui::Stroke::new(1.0, kit::hairline()));
                    x += BAND_GAP;
                }
            }
        }
    });
    ui.add_space(BAND_PAD);
}

/// The option's own price with the leg's P&L beside it and what it was sold at under them.
fn price_block(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    let tooltip = last_price_tooltip(leg.last_price_source, stale_tip);
    block_caption(ui, tr!("Option price"));
    ui.add_space(2.0);
    let (price_text, price_colour) = match leg.last_price {
        Some(last) => (price(last, &leg.currency), theme::text_primary()),
        None => ("—".to_owned(), theme::text_tertiary()),
    };
    let (pnl_text, pnl_colour) = match leg.pnl {
        Some(value) if value > 0.0 => (money(value, &leg.currency), theme::up()),
        Some(value) if value < 0.0 => (money(value, &leg.currency), theme::down()),
        Some(value) => (money(value, &leg.currency), theme::text_primary()),
        None => ("—".to_owned(), theme::text_tertiary()),
    };
    let pnl = kit::galley(
        ui,
        &pnl_text,
        FIGURE_SIZE - 2.0,
        kit::BOLD,
        pnl_colour,
        f32::INFINITY,
    );
    let gap = 8.0;
    let mut inline = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(kit::text(&price_text, FIGURE_SIZE, kit::BOLD, price_colour))
            .on_hover_text(tooltip);
        if leg.last_price_source == Some(PriceSource::Statement) {
            kit::status_badge(ui, tr!("Stale"), kit::Tone::Warning);
        }
        let spacing = ui.spacing().item_spacing.x;
        if ui.available_width() >= pnl.size().x + gap - spacing {
            ui.spacing_mut().item_spacing.x = gap;
            ui.label(pnl.clone())
                .on_hover_text(tr!("P&L at last price"));
            inline = true;
        }
    });
    if !inline {
        ui.add_space(2.0);
        ui.label(pnl).on_hover_text(tr!("P&L at last price"));
    }
    ui.add_space(2.0);
    if leg.is_sold() {
        ui.label(kit::text(
            tr!("Sold at {price}", price = price(leg.basis, &leg.currency)),
            size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    }
    if leg.last_price.is_none() {
        note_colour(
            ui,
            tr!("No quote or statement mark, so its P&L is left out.").to_owned(),
            kit::ORANGE,
        );
    }
}

/// The row under the money band when the playbook has something to say.
fn advice_band(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    ui.add_space(BAND_PAD);
    if let Some(advice) = leg.advice {
        advice_line(ui, advice, leg.last_price_source, stale_tip);
    }
    ui.add_space(BAND_PAD);
}

/// The in-the-money value per contract, in the money band's last cell.
fn intrinsic_block(ui: &mut Ui, leg: &OptionLeg) {
    block_caption(ui, tr!("Intrinsic"));
    let value = leg.intrinsic.unwrap_or_default() / leg.contracts;
    block_value(ui, &money(value, &leg.currency), intrinsic_colour(leg));
}

/// The colour of the intrinsic value: a bought option in the money is a gain and a sold one a
/// liability.
fn intrinsic_colour(leg: &OptionLeg) -> egui::Color32 {
    if leg.is_sold() {
        kit::ORANGE
    } else {
        theme::up()
    }
}

/// What assignment would take from the account: the cash a sold put would need to buy the shares,
/// or the shares a sold call would deliver, with what covers it.
fn assignment_block(ui: &mut Ui, leg: &OptionLeg) {
    let delivered = leg.contracts * derive::SHARES_PER_CONTRACT;
    match leg.contract.right {
        OptionRight::Put => {
            block_caption(ui, tr!("Liability"));
            block_value(
                ui,
                &money(leg.assignment.unwrap_or_default(), &leg.currency),
                kit::ORANGE,
            );
        }
        OptionRight::Call => {
            block_caption(ui, tr!("Shares if assigned"));
            block_value(
                ui,
                &tr!("{count} shares", count = shares(delivered)),
                theme::text_primary(),
            );
            if let Some(coverage) = leg.coverage {
                block_detail(ui, &text::coverage_label(coverage, &leg.currency));
            }
        }
    }
}

/// The sold leg's break-even, beside the assignment block.
fn breakeven_block(ui: &mut Ui, leg: &OptionLeg) {
    block_caption(ui, tr!("Break-even"));
    let text = leg.sold.as_ref().map_or_else(
        || "—".to_owned(),
        |option| price(option.breakeven(), &leg.currency),
    );
    block_value(ui, &text, theme::text_primary());
}

/// The bought contract's cost basis, in the money band's second cell.
fn basis_block(ui: &mut Ui, leg: &OptionLeg) {
    block_caption(ui, tr!("Cost basis"));
    block_value(ui, &price(leg.basis, &leg.currency), theme::text_primary());
}

/// A caption over a figure on the money band.
fn block_caption(ui: &mut Ui, text: &str) {
    ui.label(kit::text(
        text,
        size::BODY,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}

/// The figure under a caption on the money band.
fn block_value(ui: &mut Ui, text: &str, colour: egui::Color32) {
    ui.add_space(2.0);
    ui.label(kit::text(text, FIGURE_SIZE, kit::BOLD, colour));
}

/// A supporting line under a figure on the money band.
fn block_detail(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(kit::text(
        text,
        size::BODY,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}

/// The last band: the greeks as four columns divided by hairlines, with what stands in for them
/// when the chain gives no volatility. Delta wears a colour of its own — a sold leg hotter the
/// larger its absolute value, a bought leg hotter the smaller.
fn greeks_band(ui: &mut Ui, leg: &OptionLeg) {
    ui.add_space(BAND_PAD);
    if leg.greeks.is_none() {
        ui.label(kit::text(
            tr!("Implied volatility unavailable"),
            size::BODY,
            kit::REGULAR,
            kit::ORANGE,
        ));
        ui.add_space(10.0);
    }
    let (values, colours) = match leg.greeks {
        Some(greeks) => (
            [
                text::greek(greeks.delta, 2),
                text::greek(greeks.gamma, 3),
                // Theta is read per contract: a hundred shares to a contract.
                text::greek(greeks.theta * derive::SHARES_PER_CONTRACT, 3),
                text::greek(greeks.vega, 3),
            ],
            [
                delta_colour(greeks.delta, leg.is_sold()),
                theme::text_primary(),
                theme::text_primary(),
                theme::text_primary(),
            ],
        ),
        None => (
            std::array::from_fn(|_| "—".to_owned()),
            [theme::text_tertiary(); 4],
        ),
    };
    let captions = [
        tr!("Delta"),
        tr!("Gamma"),
        tr!("Theta (per day)"),
        tr!("Vega (per 1% vol)"),
    ];
    let cells = captions.len();
    let gaps = (cells - 1) as f32;
    let usable = (ui.available_width() - gaps * (GREEK_GAP + 1.0)).max(0.0);
    let cell_width = usable / cells as f32;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for index in 0..cells {
            if index > 0 {
                vertical_rule(ui, 38.0);
                ui.add_space(GREEK_GAP);
            }
            ui.allocate_ui_with_layout(
                egui::vec2(cell_width, 0.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.label(kit::text(
                        captions[index],
                        size::BODY,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.add_space(4.0);
                    ui.label(kit::text(
                        values[index].as_str(),
                        size::TITLE2 - 4.0,
                        kit::SEMIBOLD,
                        colours[index],
                    ));
                },
            );
        }
    });
    ui.add_space(4.0);
}

/// The colour a delta wears on the card, from its absolute value: under 0.1 the gain green, under
/// 0.25 amber, under 0.4 a warm orange-red, and red above that.
fn delta_colour(delta: f64, sold: bool) -> egui::Color32 {
    let delta = delta.abs();
    let step = if delta < 0.1 {
        0
    } else if delta < 0.25 {
        1
    } else if delta < 0.4 {
        2
    } else {
        3
    };
    let steps = [theme::up(), kit::ORANGE, ORANGE_RED, theme::down()];
    steps[if sold { step } else { 3 - step }]
}

/// One cell of a band: `width` wide, laid out top-down, returning the room it used.
fn band_cell(ui: &mut Ui, width: f32, content: impl FnOnce(&mut Ui)) -> egui::Rect {
    let mut rect = egui::Rect::ZERO;
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_width(width);
            content(ui);
            rect = ui.min_rect();
        },
    );
    rect
}

/// [`band_cell`] with its words inset from the cell's left edge, away from the rule before it.
fn band_cell_inset(ui: &mut Ui, width: f32, content: impl FnOnce(&mut Ui)) -> egui::Rect {
    let mut rect = egui::Rect::ZERO;
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.set_min_width(width);
            ui.spacing_mut().indent = CELL_INSET;
            let salt = ui.next_auto_id();
            ui.indent(salt, content);
            rect = ui.min_rect();
        },
    );
    rect
}

/// [`band_cell`] with its content against the cell's right edge.
fn band_cell_end(ui: &mut Ui, width: f32, content: impl FnOnce(&mut Ui)) -> egui::Rect {
    let mut rect = egui::Rect::ZERO;
    ui.allocate_ui_with_layout(
        egui::vec2(width, 0.0),
        egui::Layout::top_down(egui::Align::Max),
        |ui| {
            ui.set_min_width(width);
            content(ui);
            rect = ui.min_rect();
        },
    );
    rect
}

/// A hairline standing between two blocks on one row, `height` tall.
fn vertical_rule(ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, height), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, kit::hairline());
}

/// The moneyness badge, in the tone of the side: a sold contract is amber within 2% of its strike
/// either side, red in the money and green out of it beyond that band, while a bought one reads the
/// other way round. No underlying price at all is a neutral badge rather than nothing, so a card
/// never hides what it cannot read.
fn moneyness(ui: &mut Ui, leg: &OptionLeg) {
    match leg.moneyness {
        Some(moneyness) => kit::status_badge(
            ui,
            text::moneyness_label(moneyness),
            text::moneyness_tone(moneyness, leg.is_sold()),
        ),
        None => kit::status_badge(ui, tr!("No price"), kit::Tone::Neutral),
    };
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

/// Which cards a positions tab holds, for the sentence it says when it has none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Holding {
    Shares,
    Options,
}

/// What a positions tab says when it has no card. A statement that carries no holdings at all — or
/// no Open Positions section — is explained by [`empty`]; one that simply holds none of this kind
/// gets a one-line note.
pub(super) fn empty_tab(ui: &mut Ui, report: &ParsedPositions, holding: Holding) {
    let holds_none = !report.has_positions_section()
        || (report.positions.is_empty()
            && report.options.is_empty()
            && report.long_options.is_empty());
    if holds_none {
        empty(ui, report);
        return;
    }
    note(
        ui,
        match holding {
            Holding::Shares => tr!("The statement holds no shares.").to_owned(),
            Holding::Options => tr!("The statement holds no options.").to_owned(),
        },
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
    use crate::ui::render_tests::{Clicker, Screen};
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
                shares_section(ui, report, nav, "", &MarketPrices::default(), "");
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
        draw_options_with_vols(
            screen,
            report,
            nav,
            &std::collections::HashMap::new(),
            &MarketPrices {
                tickers: live_marks.clone(),
                ..MarketPrices::default()
            },
        )
    }

    fn draw_options_with_vols(
        screen: &mut Screen,
        report: &ParsedPositions,
        nav: Option<&Nav>,
        implied_vols: &std::collections::HashMap<String, f64>,
        market: &MarketPrices,
    ) -> eframe::egui::FullOutput {
        let mut order = OptionOrder::default();
        screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    report,
                    CashContext::new(nav, None),
                    at(0),
                    implied_vols,
                    market,
                    "",
                    &mut order,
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
        let output = draw_shares(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in [
            "NU",
            "Shares",
            "300",
            "$12.00",
            "Last price",
            "$13.47",
            "Value",
            "$4,041.00",
            "$441.00 (+12.3%)",
            "P&L at last price",
            "Average cost",
            "Total cost",
            "$3,600.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on a share card: {words:?}"
            );
        }
        assert_eq!(
            words.iter().filter(|word| *word == "Last price").count(),
            1,
            "the last price is in the header alone, not also among the stats: {words:?}"
        );
        let ticker = Screen::position_of(&output, "NU").expect("the ticker");
        let amount = Screen::position_of(&output, "$13.47").expect("the last price");
        let caption = Screen::position_of(&output, "Last price").expect("the price caption");
        assert!(
            (caption.y - ticker.y).abs() < 40.0 && caption.x > ticker.x,
            "the last price sits beside the ticker: {ticker:?}, {caption:?}"
        );
        assert!(
            amount.y <= ticker.y + 2.0,
            "the price starts on the ticker's line, not below it: {ticker:?}, {amount:?}"
        );
        assert!(
            amount.y < caption.y && amount.x > ticker.x,
            "the amount sits above its caption on the right: {amount:?}, {caption:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Mark price"),
            "a share card never says Mark price: {words:?}"
        );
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
            !share_words
                .iter()
                .any(|word| word.contains("Call ·") || word.contains("call")),
            "the share card carries no contract: {share_words:?}"
        );

        let option_words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            option_words.iter().any(|word| word == "3 × Short $18 call"),
            "{option_words:?}"
        );
        assert!(
            !option_words.iter().any(|word| word == "Detail"),
            "an option card has no detail sheet: {option_words:?}"
        );
    }

    /// The share card keeps one **Last price** caption under its amount; the option card names its
    /// price and its open P&L in two columns of their own.
    #[test]
    fn both_card_headers_lead_with_the_amount() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(19.0))],
            options: vec![call("NU", 18.0, 3.0, 6.5, 20, Some(4.1))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let share = draw_shares(&mut screen, &report, None);
        let words = Screen::words(&share);
        assert_eq!(
            words.iter().filter(|word| *word == "Last price").count(),
            1,
            "the share card keeps one Last price caption: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Mark price"),
            "no header says Mark price: {words:?}"
        );
        let amount = Screen::position_of(&share, "$19.00").expect("the share price");
        let caption = Screen::position_of(&share, "Last price").expect("the caption");
        assert!(
            amount.y < caption.y,
            "the share amount sits over its caption: {amount:?}, {caption:?}"
        );

        // The option card names its price and its open P&L, one column each.
        let mut order = OptionOrder::default();
        let mut screen = Clicker::new(vec2(1200.0, 900.0));
        let mut body = |ui: &mut Ui| {
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    &report,
                    CashContext::default(),
                    at(0),
                    &std::collections::HashMap::new(),
                    &MarketPrices {
                        contracts: std::collections::HashMap::from([(
                            "NU270115C00018000".to_owned(),
                            4.1,
                        )]),
                        ..MarketPrices::default()
                    },
                    "",
                    &mut order,
                    "",
                );
            });
        };
        screen.frame(Vec::new(), &mut body);
        screen.frame(Vec::new(), &mut body);
        let words = screen.words();
        assert!(
            !words.iter().any(|word| word == "Last price"),
            "an option card carries no Last price caption: {words:?}"
        );
        for expected in ["Option price", "$720.00"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the card: {words:?}"
            );
        }
        let price = screen
            .rects_of("$4.10")
            .first()
            .copied()
            .expect("the option price");
        let pnl = screen
            .rects_of("$720.00")
            .first()
            .copied()
            .expect("the P&L under it");
        assert!(
            pnl.left() > price.right() && (pnl.top() - price.top()).abs() < 2.0,
            "the P&L stands behind the price: {price:?}, {pnl:?}"
        );
    }

    /// An option card states delta, gamma, theta and vega from the contract's chain volatility,
    /// per contract and on the side the account holds.
    #[test]
    fn an_option_card_shows_its_greeks_from_the_chain() {
        use degenview_broker_core::option::greeks::{Greeks, american};
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 18.0, 3.0, 6.5, 20, Some(4.1))],
            ..ParsedPositions::default()
        };
        let vols = std::collections::HashMap::from([("NU270115C00018000".to_owned(), 0.42)]);
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let output =
            draw_options_with_vols(&mut screen, &report, None, &vols, &MarketPrices::default());
        let words = Screen::words(&output);
        for expected in ["Delta", "Gamma", "Theta (per day)", "Vega (per 1% vol)"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the card: {words:?}"
            );
        }
        let contract = american(
            degenview_broker_core::OptionRight::Call,
            14.0,
            18.0,
            20.0 / 365.0,
            0.04,
            0.0,
            0.42,
        )
        .expect("the model");
        let sold = Greeks {
            delta: -contract.delta,
            gamma: -contract.gamma,
            theta: -contract.theta,
            vega: -contract.vega,
        };
        for expected in [
            text::greek(sold.delta, 2),
            text::greek(sold.gamma, 3),
            text::greek(sold.theta * 100.0, 3),
            text::greek(sold.vega, 3),
        ] {
            assert!(
                words.iter().any(|word| word == &expected),
                "{expected} is not on the card: {words:?}"
            );
        }
    }

    /// Delta's colour follows its absolute value: a sold leg is green under 0.1, amber under 0.25,
    /// orange-red under 0.4 and red above that; a bought leg reads the scale the other way round.
    #[test]
    fn delta_wears_a_colour_by_its_absolute_value() {
        assert_eq!(delta_colour(0.05, true), theme::up());
        assert_eq!(delta_colour(-0.09, true), theme::up());
        assert_eq!(delta_colour(0.1, true), kit::ORANGE);
        assert_eq!(delta_colour(-0.24, true), kit::ORANGE);
        assert_eq!(delta_colour(0.25, true), ORANGE_RED);
        assert_eq!(delta_colour(-0.39, true), ORANGE_RED);
        assert_eq!(delta_colour(0.4, true), theme::down());
        assert_eq!(delta_colour(-1.0, true), theme::down());

        assert_eq!(delta_colour(0.05, false), theme::down());
        assert_eq!(delta_colour(-0.09, false), theme::down());
        assert_eq!(delta_colour(0.1, false), ORANGE_RED);
        assert_eq!(delta_colour(-0.24, false), ORANGE_RED);
        assert_eq!(delta_colour(0.25, false), kit::ORANGE);
        assert_eq!(delta_colour(-0.39, false), kit::ORANGE);
        assert_eq!(delta_colour(0.4, false), theme::up());
        assert_eq!(delta_colour(-1.0, false), theme::up());
    }

    /// The intrinsic value's colour follows the side: a bought option in the money is green and a
    /// sold one amber.
    #[test]
    fn the_intrinsic_value_wears_the_side() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 100.0, 12.0, Some(19.0))],
            options: vec![call("NU", 18.0, 1.0, 6.5, 20, None)],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let sold = &legs[0];
        assert_eq!(sold.moneyness, Some(Moneyness::InTheMoney));
        assert_eq!(intrinsic_colour(sold), kit::ORANGE);

        let mut bought = stock("NU    270115C00015000", 1.0, 3.0, Some(4.0));
        bought.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            positions: vec![stock("NU", 100.0, 12.0, Some(19.0))],
            long_options: vec![bought],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let bought = &legs[0];
        assert_eq!(bought.moneyness, Some(Moneyness::InTheMoney));
        assert_eq!(intrinsic_colour(bought), theme::up());
    }

    /// The playbook line and the summary above the cards carry a chain price's closed premium.
    #[test]
    fn an_option_card_states_the_playbook_advice() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 18.0, 1.0, 5.0, 20, Some(4.1))],
            ..ParsedPositions::default()
        };
        let prices = std::collections::HashMap::from([("NU270115C00018000".to_owned(), 1.0)]);
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let output = draw_options_with_vols(
            &mut screen,
            &report,
            None,
            &std::collections::HashMap::new(),
            &MarketPrices {
                chain_contracts: prices.clone(),
                ..MarketPrices::default()
            },
        );
        let words = Screen::words(&output);
        for expected in ["Close", "80.0% of the premium captured", "1 to close"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
    }

    /// A statement mark is marked stale, and a live quote takes its place without the mark.
    #[test]
    fn a_statement_price_is_marked_stale_and_a_live_one_is_not() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 18.0, 1.0, 5.0, 20, Some(4.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert_eq!(
            words.iter().filter(|word| *word == "Stale").count(),
            2,
            "the option's price and the underlying's both come from the statement: {words:?}"
        );
        assert!(words.iter().any(|word| word == "$14.00"), "{words:?}");

        let market = MarketPrices {
            tickers: std::collections::HashMap::from([("NU".to_owned(), 20.0)]),
            contracts: std::collections::HashMap::from([("NU270115C00018000".to_owned(), 1.0)]),
            ..MarketPrices::default()
        };
        let output = draw_options_with_vols(
            &mut screen,
            &report,
            None,
            &std::collections::HashMap::new(),
            &market,
        );
        let words = Screen::words(&output);
        assert!(
            !words.iter().any(|word| word == "Stale"),
            "a live price is not stale: {words:?}"
        );
        assert!(words.iter().any(|word| word == "$1.00"), "{words:?}");
        assert!(
            words.iter().any(|word| word == "$20.00"),
            "the live underlying price: {words:?}"
        );
    }

    /// A stock card uses the live quote when the book has one, and marks the statement's mark
    /// stale when it does not.
    #[test]
    fn a_stock_card_marks_a_statement_mark_stale() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(13.47))],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("NU".to_owned(), 20.0)]);
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(
                    ui,
                    &report,
                    None,
                    "",
                    &MarketPrices {
                        tickers: live.clone(),
                        ..MarketPrices::default()
                    },
                    "",
                );
            });
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "$6,000.00"), "{words:?}");
        assert!(!words.iter().any(|word| word == "Stale"), "{words:?}");

        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(ui, &report, None, "", &MarketPrices::default(), "");
            });
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "Stale"), "{words:?}");
        assert!(words.iter().any(|word| word == "$4,041.00"), "{words:?}");
    }

    /// Without a volatility for the contract the card keeps the greeks band and says why it is
    /// empty.
    #[test]
    fn an_option_card_without_a_volatility_says_its_greeks_are_left_out() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 18.0, 3.0, 6.5, 20, Some(4.1))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        assert!(
            words
                .iter()
                .any(|word| word == "Implied volatility unavailable"),
            "{words:?}"
        );
        assert!(words.iter().any(|word| word == "Delta"), "{words:?}");
        assert!(
            words.iter().any(|word| word == "—"),
            "the greeks keep their dashes: {words:?}"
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
        let nu = Screen::position_of(&output, "1 × Short $18 call").expect("NU");
        let sofi = Screen::position_of(&output, "1 × Short $15 call").expect("SOFI");
        assert!(
            (nu.y, nu.x) < (sofi.y, sofi.x),
            "the expiring NU leg leads: {nu:?}, {sofi:?}"
        );
    }

    /// The switch between the two option orders: risk-first raises an in-the-money leg ahead of an
    /// expiring one, while soonest-expiry reads the contract's date first. Each group is ordered on
    /// its own.
    #[test]
    fn the_option_order_switches_between_risk_and_expiry() {
        let mut bought_early = stock("DDD   270111C00010000", 1.0, 1.0, Some(2.0));
        bought_early.category = AssetCategory::Other("OPT".to_owned());
        let mut bought_late = stock("CCC   270115P00010000", 1.0, 1.0, Some(2.0));
        bought_late.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            positions: vec![
                stock("AAA", 100.0, 50.0, Some(100.0)),
                stock("CCC", 100.0, 5.0, Some(5.0)),
            ],
            options: vec![
                put("AAA", 120.0, 1.0, 20),
                call("BBB", 200.0, 1.0, 1.0, 10, None),
            ],
            long_options: vec![bought_late, bought_early],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::new(Some(&nav()), None),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let mut sold: Vec<&OptionLeg> = legs.iter().filter(|leg| leg.is_sold()).collect();
        let mut bought: Vec<&OptionLeg> = legs.iter().filter(|leg| !leg.is_sold()).collect();

        OptionOrder::RiskFirst.sort(&mut sold);
        assert_eq!(
            sold[0].underlying, "AAA",
            "the in-the-money put leads on risk"
        );
        OptionOrder::SoonestExpiry.sort(&mut sold);
        assert_eq!(
            sold[0].underlying, "BBB",
            "the expiring call leads on expiry"
        );

        OptionOrder::RiskFirst.sort(&mut bought);
        assert_eq!(bought[0].underlying, "CCC");
        OptionOrder::SoonestExpiry.sort(&mut bought);
        assert_eq!(
            bought[0].underlying, "DDD",
            "the bought group is ordered on its own"
        );
    }

    /// The picker at the options heading switches the order the cards are laid out in.
    #[test]
    fn the_sort_picker_switches_the_option_order() {
        use crate::ui::render_tests::Clicker;
        let report = ParsedPositions {
            positions: vec![stock("AAA", 100.0, 50.0, Some(100.0))],
            options: vec![
                put("AAA", 120.0, 1.0, 20),
                call("BBB", 200.0, 1.0, 1.0, 10, None),
            ],
            ..ParsedPositions::default()
        };
        let order = std::cell::Cell::new(OptionOrder::default());
        let mut screen = Clicker::new(vec2(1200.0, 900.0));
        let mut body = |ui: &mut Ui| {
            let mut current = order.get();
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    &report,
                    CashContext::default(),
                    at(0),
                    &std::collections::HashMap::new(),
                    &MarketPrices::default(),
                    "",
                    &mut current,
                    "",
                );
            });
            order.set(current);
        };
        screen.frame(Vec::new(), &mut body);
        screen.frame(Vec::new(), &mut body);
        assert_eq!(order.get(), OptionOrder::RiskFirst);
        screen.click_text(tr!("Risk first"), &mut body);
        screen.click_text(tr!("Soonest expiry"), &mut body);
        assert_eq!(
            order.get(),
            OptionOrder::SoonestExpiry,
            "{:?}",
            screen.words()
        );

        let mut order = order.get();
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                options_section(
                    ui,
                    &report,
                    CashContext::default(),
                    at(0),
                    &std::collections::HashMap::new(),
                    &MarketPrices::default(),
                    "",
                    &mut order,
                    "",
                );
            });
        });
        let aaa = Screen::position_of(&output, "1 × Short $120 put").expect("AAA");
        let bbb = Screen::position_of(&output, "1 × Short $200 call").expect("BBB");
        assert!(
            (bbb.y, bbb.x) < (aaa.y, aaa.x),
            "the soonest expiry leads after the switch: {bbb:?}, {aaa:?}"
        );
    }

    /// The action-first order raises a leg the playbook speaks about over one it does not.
    #[test]
    fn the_action_first_order_raises_an_advised_leg() {
        let report = ParsedPositions {
            options: vec![
                call("AAA", 100.0, 1.0, 5.0, 100, None),
                call("BBB", 100.0, 1.0, 5.0, 20, None),
            ],
            ..ParsedPositions::default()
        };
        let prices = std::collections::HashMap::from([("BBB270115C00100000".to_owned(), 1.0)]);
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices {
                chain_contracts: prices.clone(),
                ..MarketPrices::default()
            },
        );
        let mut ordered: Vec<&OptionLeg> = legs.iter().collect();
        OptionOrder::ActionFirst.sort(&mut ordered);
        assert_eq!(ordered[0].underlying, "BBB", "{ordered:#?}");
        assert!(ordered[0].advice.is_some());
        assert!(ordered[1].advice.is_none());
    }

    /// The value is the card's headline, with the share of the portfolio in the same row: both stand
    /// before the supporting figures, and a heavy group says its share once rather than as a
    /// separate note.
    #[test]
    fn the_value_and_weight_lead_a_share_card() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 1_000.0, 12.0, Some(19.0))],
            ..ParsedPositions::default()
        };
        let nav = Nav {
            total: 20_000.0,
            ..nav()
        };
        let mut screen = Screen::new(vec2(800.0, 1200.0));
        let output = draw_shares(&mut screen, &report, Some(&nav));
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "95%"), "{words:?}");
        assert!(
            words.iter().any(|word| word == "% of portfolio"),
            "{words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "95% of the account"),
            "the share is in the value row, not a second note: {words:?}"
        );
        let value = Screen::position_of(&output, "Value").expect("the value caption");
        let weight = Screen::position_of(&output, "% of portfolio").expect("the portfolio caption");
        let supporting = Screen::position_of(&output, "Average cost").expect("the supporting row");
        assert!(
            (value.y, value.x) < (supporting.y, supporting.x),
            "the value leads the supporting figures: {value:?}, {supporting:?}"
        );
        assert!(
            (weight.y, weight.x) < (supporting.y, supporting.x),
            "the share leads the supporting figures: {weight:?}, {supporting:?}"
        );
    }

    #[test]
    fn the_cards_use_more_columns_only_when_the_page_is_wide() {
        assert_eq!(columns_for(320.0), 1);
        assert_eq!(columns_for(899.0), 1);
        assert_eq!(columns_for(900.0), 2);
        assert_eq!(columns_for(1088.0), 2);
        assert_eq!(columns_for(1449.0), 2);
        assert_eq!(columns_for(1499.0), 2);
        assert_eq!(columns_for(1619.0), 2);
        assert_eq!(columns_for(1620.0), 3);
        assert_eq!(columns_for(1568.0), 2);
        assert_eq!(columns_for(1648.0), 3);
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
                .any(|word| word.contains("No quote or statement mark")),
            "{words:?}"
        );
        assert_eq!(
            words.iter().filter(|word| *word == "Last price").count(),
            1,
            "the header keeps its caption with a dash: {words:?}"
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
                shares_section(ui, &report, None, "nu", &MarketPrices::default(), "");
            });
        });
        let words = Screen::words(&output);
        assert!(words.iter().any(|word| word == "NU"), "{words:?}");
        assert!(!words.iter().any(|word| word == "SOFI"), "{words:?}");

        let output = screen.run(Vec::new(), |ui| {
            crate::ui::brokers::centred(ui, |ui| {
                shares_section(ui, &report, None, "zzz", &MarketPrices::default(), "");
            });
        });
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word.contains("No share matches")),
            "{words:?}"
        );
    }

    /// An option in the money states its intrinsic value per contract, from the statement's own
    /// stock price, in the money band beside the break-even; the contracts held lead the name and
    /// the moneyness badge stands under it.
    #[test]
    fn an_option_in_the_money_states_its_intrinsic_amount() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(15.42))],
            options: vec![call("NU", 15.0, 3.0, 1.0, 20, Some(2.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let market = MarketPrices {
            contracts: std::collections::HashMap::from([("NU270115C00015000".to_owned(), 2.0)]),
            ..MarketPrices::default()
        };
        let output = draw_options_with_vols(
            &mut screen,
            &report,
            None,
            &std::collections::HashMap::new(),
            &market,
        );
        let words = Screen::words(&output);
        for expected in [
            "3 × Short $15 call",
            "Option price",
            "$2.00",
            "Sold at $1.00",
            "-$300.00",
            "In the money",
            "Intrinsic",
            "$42.00",
            "$15.42",
            "Shares if assigned",
            "300 shares",
            "covered 3/3",
            "Break-even",
            "$16.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the option card: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "Last price"),
            "an option card carries no Last price caption: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Mark price"),
            "an option card never says Mark price: {words:?}"
        );
        let title = Screen::position_of(&output, "3 × Short $15 call").expect("the contract title");
        let badge = Screen::position_of(&output, "In the money").expect("the moneyness badge");
        let price_caption =
            Screen::position_of(&output, "Option price").expect("the price caption");
        let price = Screen::position_of(&output, "$2.00").expect("the price");
        let pnl = Screen::position_of(&output, "-$300.00").expect("the P&L");
        let intrinsic = Screen::position_of(&output, "$42.00").expect("the intrinsic");
        let break_even = Screen::position_of(&output, "$16.00").expect("the break-even");
        assert!(
            title.y < price_caption.y && price_caption.y < price.y && (price.y - pnl.y).abs() < 1.5,
            "the P&L stands beside the price: {title:?}, {price_caption:?}, {price:?}, {pnl:?}"
        );
        assert!(
            pnl.x > price.x,
            "the P&L stands behind the price: {price:?}, {pnl:?}"
        );
        assert!(
            badge.y > title.y && badge.x > title.x && badge.x - title.x < 40.0,
            "the badge stands under the contract's name in the head: {title:?}, {badge:?}"
        );
        assert!(
            intrinsic.x > break_even.x && (intrinsic.y - break_even.y).abs() < 8.0,
            "the intrinsic value stands next to the break-even in the money band: \
             {break_even:?}, {intrinsic:?}"
        );
        assert_eq!(
            last_price_tooltip(Some(PriceSource::Statement), "stale"),
            "stale"
        );
        assert_eq!(
            last_price_tooltip(Some(PriceSource::Live), ""),
            tr!("From the latest quote.")
        );
    }

    /// The card's head names the ticker, the contract and the expiry: the ticker large, the
    /// contracts held leading the contract's name beside it, and the expiry as a date-and-days tile
    /// on the right.
    #[test]
    fn the_option_header_names_the_ticker_the_contract_and_the_expiry() {
        let mut option = put("ORCL", 200.0, 1.0, 20);
        option.mark_price = Some(4.0);
        let mut held = stock(&option.symbol, -1.0, 1.0, Some(4.0));
        held.category = AssetCategory::Other("OPT".to_owned());
        let report = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 200.0, Some(250.0)), held],
            options: vec![option],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in [
            "ORCL",
            "1 × Short $200 put",
            "Out of the money",
            "Jan 21, 2027",
            "20",
            "days left",
            "$250.00",
            "$4.00",
            "-$300.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the header: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "Sold" || word == "Bought"),
            "the side is named in the contract's own title: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word.contains("15JAN27")),
            "the statement's description is gone: {words:?}"
        );
        assert!(
            !words
                .iter()
                .any(|word| word == "Mark price" || word == "Last price"),
            "the header says neither Mark price nor Last price: {words:?}"
        );
        let ticker = Screen::position_of(&output, "ORCL").expect("the ticker");
        let stock = Screen::position_of(&output, "$250.00").expect("the stock price");
        let title = Screen::position_of(&output, "1 × Short $200 put").expect("the name");
        let badge = Screen::position_of(&output, "Out of the money").expect("the badge");
        let expiry = Screen::position_of(&output, "Jan 21, 2027").expect("the expiry");
        let days = Screen::position_of(&output, "20").expect("the days left");
        assert!(
            stock.y > ticker.y && (stock.x - ticker.x).abs() < 1.5,
            "the stock's price stands under the ticker: {ticker:?}, {stock:?}"
        );
        assert!(
            title.x > ticker.x && (title.y - ticker.y).abs() < 2.0,
            "the name stands beside the ticker: {ticker:?}, {title:?}"
        );
        assert!(
            badge.y > title.y && badge.x > title.x && badge.x - title.x < 40.0,
            "the moneyness badge stands under the name: {title:?}, {badge:?}"
        );
        assert!(
            expiry.x > title.x && days.x > expiry.x,
            "the expiry tile stands on the right: {expiry:?}, {days:?}"
        );
        assert!(
            days.y > expiry.y,
            "the days left stand under the date: {expiry:?}, {days:?}"
        );
    }

    /// A leg inside the 2% band is near on either side of the strike: a sold put 13 at 12.90 wears
    /// the amber near badge while still stating how far in the money it is, and keeps the risk-first
    /// rank of a leg in the money.
    #[test]
    fn a_leg_in_the_money_near_the_strike_is_amber_and_still_ranks_first() {
        let report = ParsedPositions {
            positions: vec![
                stock("NU", 100.0, 13.0, Some(12.9)),
                stock("SOFI", 100.0, 10.0, Some(10.0)),
            ],
            options: vec![put("NU", 13.0, 1.0, 20), put("SOFI", 5.0, 1.0, 20)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in ["Near the strike", "$10.00", "Out of the money"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the cards: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "In the money"),
            "a contract inside the band is near, not in the money: {words:?}"
        );

        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let nu = legs
            .iter()
            .find(|leg| leg.underlying == "NU")
            .expect("the NU leg");
        assert_eq!(nu.moneyness, Some(Moneyness::Near));
        let intrinsic = nu.intrinsic.expect("an ITM amount");
        assert!(
            (intrinsic - 10.0).abs() < 1e-9,
            "the ITM amount is kept: {intrinsic}"
        );
        assert_eq!(option_rank(nu), 1, "it keeps the in-the-money rank");
    }

    /// One summary above the sold cards states every open sold put's assignment against the
    /// account's cash, while each card states only its own need in its assignment panel.
    #[test]
    fn the_sold_puts_share_one_assignment_summary() {
        let report = ParsedPositions {
            options: vec![put("NU", 18.0, 2.0, 20), put("SOFI", 16.0, 1.0, 20)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&nav())));
        assert_eq!(
            words
                .iter()
                .filter(|word| *word == "Assignment cash $5,200.00 of $40,000.00 cash · 13%")
                .count(),
            1,
            "one summary, not one per put: {words:?}"
        );
        assert_eq!(
            words.iter().filter(|word| *word == "Liability").count(),
            2,
            "one liability panel per put: {words:?}"
        );
        for expected in ["$3,600.00", "$1,600.00"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from its card: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word.contains("short")),
            "the cards state no shortfall of their own: {words:?}"
        );

        let mut short = nav();
        short.cash = Some(3_000.0);
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&short)));
        assert!(
            words.iter().any(|word| word
                == "Assignment cash $5,200.00 of $3,000.00 cash · 100% · short $2,200.00"),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "$3,600.00"),
            "the card keeps its own need when the cash is short: {words:?}"
        );

        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words.iter().any(|word| word == "$3,600.00"),
            "the card states its need without a cash figure: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word.starts_with("Assignment cash")),
            "no summary without a cash figure: {words:?}"
        );
    }

    /// A put no rate converts is counted in the summary's line and keeps its own need in its
    /// assignment panel.
    #[test]
    fn the_summary_counts_a_put_it_could_not_convert() {
        let mut gbp = put("SAP", 10.0, 1.0, 20);
        gbp.currency = "GBP".to_owned();
        let report = ParsedPositions {
            options: vec![put("NU", 18.0, 1.0, 20), gbp],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&nav())));
        assert!(
            words.iter().any(|word| word
                == "Assignment cash $1,800.00 of $40,000.00 cash · 5% · 1 not converted"),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "£1,000.00"),
            "the unconverted put keeps its own need: {words:?}"
        );
    }

    /// A USD option in a EUR account is converted into the cash's currency for the summary, while
    /// its card still states the need in dollars.
    #[test]
    fn a_sold_put_in_another_currency_is_converted_for_the_summary() {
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
                    &MarketPrices::default(),
                    "",
                    &mut OptionOrder::default(),
                    "",
                );
            });
        });
        let words = Screen::words(&output);
        for expected in [
            "$10,000.00",
            "Assignment cash €8,000.00 of €12,000.00 cash · 67%",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word.contains("converted")),
            "the card no longer says converted: {words:?}"
        );
    }

    /// The cash bar's fraction is the share of the cash the assignment needs, kept to the bar's
    /// full width.
    #[test]
    fn the_cash_bar_fraction_reads_the_cover() {
        assert!((derive::assignment_fraction(2_000.0, 25_000.0) - 0.08).abs() < 1e-9);
        assert!((derive::assignment_fraction(30_000.0, 25_000.0) - 1.0).abs() < 1e-9);
    }

    /// The expiry tile, and the moneyness tones by side: a sold contract is red in the money and
    /// green out of it, a bought one the other way round, and both are amber near the strike.
    #[test]
    fn the_option_states_its_expiry_and_its_moneyness_tone() {
        assert_eq!(
            text::moneyness_tone(Moneyness::InTheMoney, true),
            kit::Tone::Bad
        );
        assert_eq!(
            text::moneyness_tone(Moneyness::Near, true),
            kit::Tone::Warning
        );
        assert_eq!(
            text::moneyness_tone(Moneyness::OutOfTheMoney, true),
            kit::Tone::Good
        );
        assert_eq!(
            text::moneyness_tone(Moneyness::InTheMoney, false),
            kit::Tone::Good
        );
        assert_eq!(
            text::moneyness_tone(Moneyness::Near, false),
            kit::Tone::Warning
        );
        assert_eq!(
            text::moneyness_tone(Moneyness::OutOfTheMoney, false),
            kit::Tone::Bad
        );
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 15.0, 1.0, 1.0, 3, Some(1.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        for expected in ["3", "days left"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the expiry tile: {words:?}"
            );
        }
        assert!(
            words.iter().any(|word| word == "Out of the money"),
            "{words:?}"
        );
        assert_eq!(text::expiry_colour(46), theme::up());
        assert_eq!(text::expiry_colour(45), kit::ORANGE);
        assert_eq!(text::expiry_colour(22), kit::ORANGE);
        assert_eq!(text::expiry_colour(21), theme::down());
        assert_eq!(text::expiry_colour(0), theme::down());
        assert_eq!(text::expiry_colour(-1), theme::down());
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
        let market = MarketPrices {
            contracts: std::collections::HashMap::from([("NU270115C00015000".to_owned(), 4.5)]),
            ..MarketPrices::default()
        };
        let output = draw_options_with_vols(
            &mut screen,
            &report,
            None,
            &std::collections::HashMap::new(),
            &market,
        );
        let words = Screen::words(&output);
        for expected in [
            "Bought options",
            "2 × Long $15 call",
            "Cost basis",
            "$3.00",
            "$4.50",
            "$300.00",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the long option card: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "Last price"),
            "the bought card carries no Last price caption: {words:?}"
        );
        let price = Screen::position_of(&output, "$4.50").expect("the price");
        let pnl = Screen::position_of(&output, "$300.00").expect("the P&L");
        assert!(
            pnl.x > price.x && (pnl.y - price.y).abs() < 1.5,
            "the P&L stands beside the price: {price:?}, {pnl:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Mark price"),
            "the bought card never says Mark price: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Liability"),
            "a bought leg assigns nothing: {words:?}"
        );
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
        for expected in ["Sold options", "Bought options"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from the dashboard: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == "Sold" || word == "Bought"),
            "the side stands in the group's name, not on a card: {words:?}"
        );

        let sold_heading = Screen::position_of(&output, "Sold options").expect("the sold group");
        let sold = Screen::position_of(&output, "1 × Short $18 call").expect("the sold card");
        let bought_heading =
            Screen::position_of(&output, "Bought options").expect("the bought group");
        let bought_card =
            Screen::position_of(&output, "1 × Long $15 call").expect("the bought card");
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

    /// A quote-derived intrinsic amount states the same figure as the statement's own mark and
    /// carries no marker saying where the price came from: the dashboard's single note covers it.
    #[test]
    fn a_quote_priced_intrinsic_carries_no_quote_mark() {
        let report = ParsedPositions {
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options_with_marks(&mut screen, &report, None, &live));
        for expected in ["$5,000.00"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing: {words:?}"
            );
        }
        assert!(!words.iter().any(|word| word == "· quote"), "{words:?}");

        let held = ParsedPositions {
            positions: vec![stock("ORCL", 10.0, 100.0, Some(150.0))],
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let words = Screen::words(&draw_options_with_marks(&mut screen, &held, None, &live));
        assert!(words.iter().any(|word| word == "$5,000.00"), "{words:?}");
        assert!(!words.iter().any(|word| word == "· quote"), "{words:?}");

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
        assert!(words.iter().any(|word| word == "$4,000.00"), "{words:?}");
        assert!(!words.iter().any(|word| word == "· quote"), "{words:?}");
    }

    /// The dashboard says live quotes lead, the chain follows and the statement's mark is the last
    /// resort, marked stale.
    #[test]
    fn the_dashboard_says_live_prices_lead() {
        let report = ParsedPositions {
            options: vec![call("NU", 18.0, 1.0, 1.0, 20, None)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 900.0));
        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words.iter().any(|word| word
                == "Live quotes come first; the option chain follows, and the statement's mark is the last resort, marked stale."),
            "{words:?}"
        );
    }
    /// A signed percentage keeps its sign and one decimal.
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
