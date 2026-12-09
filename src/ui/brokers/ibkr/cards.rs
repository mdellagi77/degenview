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
use crate::i18n::{join_list, tr, tr_c, tr_n};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::{Nav, OptionRight, ParsedPositions};
use eframe::egui::{self, Ui};

/// The usable width at which the cards get two columns.
const TWO_COLUMN_MIN_WIDTH: f32 = 900.0;
/// The gap between the two columns and between two cards above each other.
const CARD_GAP: f32 = 10.0;
/// The room above and below an option card's expiry row when its ring is drawn, so the gauge never
/// touches the figures above it or the card's edge. A leg without a ring keeps its label tight.
const RING_PADDING: f32 = 2.0;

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
        layout(ui, &sold, |ui, leg| {
            option_card(ui, leg, cash, now_ms, stale_tip)
        });
        drew = true;
    }
    if !bought.is_empty() {
        if drew {
            ui.add_space(18.0);
        }
        group_title(ui, tr!("Bought options"));
        order.sort(&mut bought);
        layout(ui, &bought, |ui, leg| {
            option_card(ui, leg, cash, now_ms, stale_tip)
        });
    }
    note(
        ui,
        tr!("Live quotes come first; the option chain follows, and the statement's mark is the last resort, marked stale.")
            .to_owned(),
    );
    note(
        ui,
        tr!("Greeks use the option chain's implied volatility; they are per share, on the side held.")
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
        theme::UP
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
            Some(value) if value > 0.0 => theme::UP,
            Some(value) if value < 0.0 => theme::DOWN,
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

/// The frame of an option card: the shared card frame, with a slightly tighter bottom on a bought
/// card, whose figures end at the expiry label rather than a sold leg's assignment line.
fn option_card_frame(sold: bool) -> egui::Frame {
    let frame = kit::card_frame(false);
    if sold {
        frame
    } else {
        frame.inner_margin(egui::Margin {
            bottom: 8,
            ..frame.inner_margin
        })
    }
}

/// The room the level bar keeps at a sold put's right edge, and the gap before it.
const LEVEL_GAP: f32 = 12.0;
/// The room a dial's plane keeps above and below its cells, and the plane's corner radius.
const PLANE_PAD: f32 = 10.0;
const PLANE_RADIUS: f32 = 8.0;
/// The lines a dial's reading and its caption stand on, kept level whether the reading is delta's
/// headline or the others' body size.
const DIAL_READING_LINE: f32 = 22.0;
const DIAL_CAPTION_LINE: f32 = 14.0;

/// One option leg: what it is, how it stands against the underlying, the premium or cost, the
/// latest price with the gain or loss there, the greeks as four dials, how long it has and what
/// covers it. A sold put's assignment need is a level bar standing up at the card's right edge.
fn option_card(ui: &mut Ui, leg: &OptionLeg, cash: CashContext, now_ms: i64, stale_tip: &str) {
    option_card_frame(leg.is_sold()).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let origin = ui.cursor().min;
        let gutter = LEVEL_GAP + bar::LEVEL_WIDTH;
        let mut bottom = origin.y;
        ui.allocate_ui_with_layout(
            egui::vec2((width - gutter).max(0.0), 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                head(ui, leg, stale_tip);
                signals(ui, leg, stale_tip);
                option_figures(ui, leg);
                greeks_plane(ui, leg);
                expiry(ui, leg, now_ms);
                assignment(ui, leg, cash);
                if leg.last_price.is_none() {
                    note_colour(
                        ui,
                        tr!("No quote or statement mark, so its P&L is left out.").to_owned(),
                        kit::ORANGE,
                    );
                }
                if leg.greeks.is_none() && leg.days > 0 && leg.underlying_price.is_some() {
                    note_colour(
                        ui,
                        tr!("No implied volatility for this contract, so its greeks are left out.")
                            .to_owned(),
                        kit::ORANGE,
                    );
                }
                if leg.is_sold() {
                    ui.add_space(2.0);
                }
                bottom = ui.min_rect().bottom();
            },
        );
        if let Some((fraction, colour)) = assignment_bar(leg, cash) {
            let rail = egui::Rect::from_min_max(
                egui::pos2(origin.x + width - bar::LEVEL_WIDTH, origin.y),
                egui::pos2(origin.x + width, bottom),
            );
            bar::level(ui.painter(), rail, fraction, colour);
        }
    });
}

/// The card's head: what the contract is and where its underlying stands on the left; the option's
/// own price with what the leg has made at it, right-aligned, on the right.
fn head(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    let title = text::leg_title(
        leg.contracts,
        &leg.underlying,
        leg.contract.right,
        leg.contract.strike,
        leg.expiry_day(),
    );
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                moneyness(ui, leg);
                ui.add(
                    egui::Label::new(kit::text(
                        &title,
                        size::BODY + 1.0,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                    ))
                    .wrap(),
                );
            });
            underlying_line(ui, leg, stale_tip);
        });
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                option_price(ui, leg, stale_tip);
            },
        );
    });
}

/// The option's own price with the leg's gain or loss under it, right-aligned: the price leads and
/// the P&L takes the colour of its sign. A price only the statement carries wears a **Stale** badge
/// beside it; a leg with no price is a dash.
fn option_price(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    let tooltip = last_price_tooltip(leg.last_price_source, stale_tip);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (text, colour) = match leg.last_price {
            Some(last) => (price(last, &leg.currency), theme::text_primary()),
            None => ("—".to_owned(), theme::text_tertiary()),
        };
        ui.label(kit::text(&text, size::TITLE2, kit::SEMIBOLD, colour))
            .on_hover_text(tooltip);
        if leg.last_price_source == Some(PriceSource::Statement) {
            kit::status_badge(ui, tr!("Stale"), kit::Tone::Warning);
        }
    });
    let (text, colour) = match leg.pnl {
        Some(value) if value > 0.0 => (money(value, &leg.currency), theme::UP),
        Some(value) if value < 0.0 => (money(value, &leg.currency), theme::DOWN),
        Some(value) => (money(value, &leg.currency), theme::text_primary()),
        None => ("—".to_owned(), theme::text_tertiary()),
    };
    ui.label(kit::text(&text, size::BODY, kit::SEMIBOLD, colour))
        .on_hover_text(tr!("P&L at last price"));
}

/// What a person has to see before the figures: how far in the money the contract stands and what
/// the playbook suggests.
fn signals(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    if let Some(amount) = leg.intrinsic {
        ui.add_space(6.0);
        ui.label(kit::text(
            tr!("ITM by {amount}", amount = money(amount, &leg.currency)),
            size::CAPTION + 0.5,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
    }
    if let Some(advice) = leg.advice {
        ui.add_space(6.0);
        advice_line(ui, advice, leg.last_price_source, stale_tip);
    }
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

/// The underlying and where it stands, under the contract's name: `NU $20.50`, with a **Stale**
/// badge when only the statement carries its price, and a dash when no source has one.
fn underlying_line(ui: &mut Ui, leg: &OptionLeg, stale_tip: &str) {
    let tooltip = last_price_tooltip(leg.underlying_source, stale_tip);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(kit::text(
            &leg.underlying,
            size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .on_hover_text(tooltip);
        let (text, colour) = match leg.underlying_price {
            Some(last) => (price(last, &leg.currency), theme::text_primary()),
            None => ("—".to_owned(), theme::text_tertiary()),
        };
        ui.label(kit::text(&text, size::BODY, kit::SEMIBOLD, colour))
            .on_hover_text(tooltip);
        if leg.underlying_source == Some(PriceSource::Statement) {
            kit::status_badge(ui, tr!("Stale"), kit::Tone::Warning);
        }
    });
}

/// The leg's figures: what it was sold for or cost, and where it breaks even. The contracts stand
/// before the card's name, the price and P&L in its head, and the greeks in their own plane.
fn option_figures(ui: &mut Ui, leg: &OptionLeg) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 22.0;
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
    });
}

/// Where a greek stands on its dial: the value over what the dial spans, kept to −1…1. `None` when
/// the dial has no span to read against.
fn dial_reading(value: f64, span: f64) -> Option<f64> {
    (span > 1e-9).then(|| (value / span).clamp(-1.0, 1.0))
}

/// The four greeks as dials on one inset plane: delta, gamma, theta and vega, each filled from zero
/// and read out under its arc. Delta spans −1 to 1; the others span the contract's own peak at its
/// strike, so a dial also says how close to the strike the contract stands. A leg without a
/// volatility keeps the plane and shows a dash under each caption.
fn greeks_plane(ui: &mut Ui, leg: &OptionLeg) {
    ui.add_space(10.0);
    let width = ui.available_width();
    let height = PLANE_PAD
        + bar::DIAL_RADIUS
        + 6.0
        + DIAL_READING_LINE
        + 2.0
        + DIAL_CAPTION_LINE
        + PLANE_PAD;
    let (plane, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    kit::paint_well(ui, plane, PLANE_RADIUS);
    let painter = ui.painter();

    let gamma = leg
        .greeks
        .zip(leg.span)
        .and_then(|(greeks, span)| dial_reading(greeks.gamma, span.gamma));
    let theta = leg
        .greeks
        .zip(leg.span)
        .and_then(|(greeks, span)| dial_reading(greeks.theta, span.theta));
    let vega = leg
        .greeks
        .zip(leg.span)
        .and_then(|(greeks, span)| dial_reading(greeks.vega, span.vega));
    let readings = [leg.greeks.map(|greeks| greeks.delta), gamma, theta, vega];
    let values = match leg.greeks {
        Some(greeks) => [
            text::greek(greeks.delta, 2),
            text::greek(greeks.gamma, 3),
            text::greek(greeks.theta, 3),
            text::greek(greeks.vega, 3),
        ],
        None => std::array::from_fn(|_| "—".to_owned()),
    };
    let captions = [
        tr!("Delta"),
        tr!("Gamma"),
        tr!("Theta (per day)"),
        tr!("Vega (per 1% vol)"),
    ];
    let sizes = [size::TITLE2, size::BODY, size::BODY, size::BODY];
    let tips = [
        tr!("Per share, on the side held. The dial spans −1 to 1."),
        tr!("Per share, on the side held. The dial spans this contract's peak at its strike."),
        tr!(
            "Per share per day, on the side held. The dial spans this contract's peak at its strike."
        ),
        tr!(
            "Per share for one point of volatility, on the side held. The dial spans this \
             contract's peak at its strike."
        ),
    ];
    let colour = if leg.greeks.is_some() {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    let cell_width = width / readings.len() as f32;
    for index in 0..readings.len() {
        let left = plane.left() + cell_width * index as f32;
        let cell = egui::Rect::from_min_size(
            egui::pos2(left, plane.top()),
            egui::vec2(cell_width, height),
        );
        if index > 0 {
            kit::outline::paint_divider(painter, left, cell);
        }
        let center = egui::pos2(cell.center().x, plane.top() + PLANE_PAD + bar::DIAL_RADIUS);
        bar::dial(painter, center, readings[index]);
        let value = kit::galley_fitted(
            ui,
            &values[index],
            sizes[index],
            kit::SEMIBOLD,
            colour,
            cell_width - 12.0,
        );
        let reading_line = center.y + 6.0;
        painter.galley(
            egui::pos2(
                center.x - value.size().x / 2.0,
                reading_line + (DIAL_READING_LINE - value.size().y) / 2.0,
            ),
            value,
            colour,
        );
        let caption = kit::galley_fitted(
            ui,
            captions[index],
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
            cell_width - 12.0,
        );
        painter.galley(
            egui::pos2(
                center.x - caption.size().x / 2.0,
                reading_line
                    + DIAL_READING_LINE
                    + 2.0
                    + (DIAL_CAPTION_LINE - caption.size().y) / 2.0,
            ),
            caption,
            theme::text_secondary(),
        );
        ui.interact(
            cell,
            ui.scope_id().with(("ibkr-greek", leg.key.as_str(), index)),
            egui::Sense::hover(),
        )
        .on_hover_text(tips[index]);
    }
}

/// How far through its life the contract is, as a small ring beside the expiry label: green with
/// more than 45 days left, amber down to three weeks, red once it has expired. The ring is drawn
/// only for a sold leg the statement gives a sale date for; a bought or undated leg keeps the label
/// alone. A drawn ring gets a little room above and below its row so it sits clear of the figures
/// and the card's edge.
fn expiry(ui: &mut Ui, leg: &OptionLeg, now_ms: i64) {
    ui.add_space(8.0);
    let colour = text::expiry_colour(leg.days);
    let progress = leg.expiry_progress(now_ms);
    let padding = expiry_padding(progress.is_some());
    if padding > 0.0 {
        ui.add_space(padding);
    }
    ui.horizontal(|ui| {
        if let Some(progress) = progress {
            bar::ring(ui, progress, colour);
            ui.add_space(6.0);
        }
        ui.label(kit::text(
            leg.expiry_label(),
            size::CAPTION + 0.5,
            kit::REGULAR,
            colour,
        ));
    });
    if padding > 0.0 {
        ui.add_space(padding);
    }
}

/// The vertical breathing room an expiry row takes above and below its ring: a ring needs it to sit
/// clear of the figures above and the card's edge, while a bought or undated leg keeps its label
/// tight.
fn expiry_padding(has_ring: bool) -> f32 {
    if has_ring { RING_PADDING } else { 0.0 }
}

/// The cash a sold put's assignment would take, as one line in the option's own currency and — where
/// the need converts and the statement states cash — a thin bar against the account's cash. A put
/// whose conversion or cash the statement cannot show keeps the plain line and no bar.
fn assignment(ui: &mut Ui, leg: &OptionLeg, cash: CashContext) {
    if let Some(assignment) = leg.assignment {
        let bar = assignment_bar(leg, cash);
        let colour = bar.map_or(kit::ORANGE, |(_, colour)| colour);
        note_colour(
            ui,
            tr!(
                "Assignment {amount}",
                amount = money(assignment, &leg.currency)
            ),
            colour,
        );
        if let Some((fraction, colour)) = bar {
            ui.add_space(3.0);
            bar::progress(ui, fraction, colour);
        }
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

/// The bar a sold put's card draws: the need in the account's currency over its cash, and the colour
/// that says whether the cash covers it. `None` when the need cannot be converted or no cash is
/// stated; the card then draws its line alone.
fn assignment_bar(leg: &OptionLeg, cash: CashContext) -> Option<(f64, egui::Color32)> {
    let need = leg.assignment_base?;
    let available = cash.nav?.cash?;
    let coverage = leg.coverage.unwrap_or(Coverage::CashUnknown);
    Some((
        derive::assignment_fraction(need, available),
        assignment_colour(coverage),
    ))
}

/// The cash bar's colour: the theme's gain green when the cash covers it, amber when it does not.
fn assignment_colour(coverage: Coverage) -> egui::Color32 {
    if coverage.is_full() {
        theme::UP
    } else {
        kit::ORANGE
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
            !share_words.iter().any(|word| word.contains("Call ·")),
            "the share card carries no contract: {share_words:?}"
        );

        let option_words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            option_words
                .iter()
                .any(|word| word == "3 × NU 18 Call · Jan 21, 2027"),
            "{option_words:?}"
        );
        assert!(
            !option_words.iter().any(|word| word == "Detail"),
            "an option card has no detail sheet: {option_words:?}"
        );
    }

    /// The share card keeps one **Last price** caption under its amount; the option card carries no
    /// caption and puts the gain or loss under its price instead, both right-aligned.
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

        // The option card has no caption: its P&L takes the place under the price.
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
                    &MarketPrices::default(),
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
            price.bottom() < pnl.top() + 1.0,
            "the P&L sits under the price: {price:?}, {pnl:?}"
        );
        assert!(
            (price.right() - pnl.right()).abs() < 1.5,
            "the price and the P&L end on the card's right edge: {price:?}, {pnl:?}"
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
            text::greek(sold.theta, 3),
            text::greek(sold.vega, 3),
        ] {
            assert!(
                words.iter().any(|word| word == &expected),
                "{expected} is not on the card: {words:?}"
            );
        }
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

    /// Without a volatility for the contract the card keeps the row and says why it is empty.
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
                .any(|word| word.contains("No implied volatility")),
            "{words:?}"
        );
        assert!(words.iter().any(|word| word == "Delta"), "{words:?}");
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
        let nu = Screen::position_of(&output, "1 × NU 18 Call · Jan 4, 2027").expect("NU");
        let sofi = Screen::position_of(&output, "1 × SOFI 15 Call · Jan 21, 2027").expect("SOFI");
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
        let aaa = Screen::position_of(&output, "1 × AAA 120 Put · Jan 21, 2027").expect("AAA");
        let bbb = Screen::position_of(&output, "1 × BBB 200 Call · Jan 11, 2027").expect("BBB");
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

    /// The expiry ring's arc is the elapsed share of the contract's life, complete at or after
    /// expiry; a bought or undated leg has no fraction to draw.
    #[test]
    fn the_expiry_ring_fills_with_the_elapsed_share_of_the_life() {
        let mut option = call("NU", 18.0, 1.0, 1.0, 10, None);
        option.sold_at_ms = Some(at(0));
        let report = ParsedPositions {
            options: vec![option],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(4),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert!((legs[0].expiry_progress(at(4)).expect("a sale date") - 0.4).abs() < 1e-9);
        assert_eq!(legs[0].expiry_progress(at(10)), Some(1.0));
        assert_eq!(legs[0].expiry_progress(at(20)), Some(1.0));

        let mut bought = stock("SOFI  270111C00015000", 1.0, 3.0, Some(4.5));
        bought.category = AssetCategory::Other("OPT".to_owned());
        let long = ParsedPositions {
            long_options: vec![bought],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &long,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert_eq!(legs[0].expiry_progress(at(0)), None);
        assert_eq!(legs[0].expiry_progress(at(30)), None);
    }

    /// The rings a frame painted, by centre: the expiry ring's strokes are circles of its own
    /// radius, while a status badge's dot is a small filled one, so a card with no ring paints none
    /// of them.
    fn ring_centres(output: &eframe::egui::FullOutput) -> Vec<egui::Pos2> {
        fn walk(shape: &egui::Shape, centres: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Circle(circle) if circle.radius > 10.0 => {
                    centres.push(circle.center);
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| walk(shape, centres));
                }
                _ => {}
            }
        }
        let mut centres = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut centres);
        }
        centres
    }

    /// How many rings a frame painted.
    fn rings(output: &eframe::egui::FullOutput) -> usize {
        ring_centres(output).len()
    }

    /// The ring belongs to a sold option the statement carries a sale date for: a bought leg and a
    /// sold leg without a sale date paint their expiry label alone.
    #[test]
    fn only_a_sold_option_with_a_sale_date_draws_a_ring() {
        let mut dated = call("NU", 18.0, 1.0, 1.0, 20, None);
        dated.sold_at_ms = Some(at(0));
        let dated = ParsedPositions {
            options: vec![dated],
            ..ParsedPositions::default()
        };
        let mut bought = stock("SOFI  270111C00015000", 1.0, 3.0, Some(4.5));
        bought.category = AssetCategory::Other("OPT".to_owned());
        let long = ParsedPositions {
            long_options: vec![bought],
            ..ParsedPositions::default()
        };
        let undated = ParsedPositions {
            options: vec![call("SOFI", 15.0, 1.0, 1.0, 20, None)],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = draw_options(&mut screen, &dated, None);
        assert!(rings(&output) > 0, "a dated sale paints its ring");
        let output = draw_options(&mut screen, &long, None);
        assert_eq!(rings(&output), 0, "a bought leg paints no ring");
        let output = draw_options(&mut screen, &undated, None);
        assert_eq!(rings(&output), 0, "an undated sold leg paints no ring");
    }

    /// The expiry row gives its ring two points of room above and below, and a leg without a ring
    /// keeps its label tight.
    #[test]
    fn the_expiry_row_pads_only_a_ring() {
        let mut dated = call("NU", 18.0, 1.0, 1.0, 20, None);
        dated.sold_at_ms = Some(at(0));
        let report = ParsedPositions {
            options: vec![dated],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(4),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let leg = &legs[0];
        let mut start = 0.0;
        let mut end = 0.0;
        let mut screen = Screen::new(vec2(600.0, 200.0));
        let output = screen.run(Vec::new(), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                start = ui.cursor().top();
                expiry(ui, leg, at(4));
                end = ui.cursor().top();
            });
        });
        let centres = ring_centres(&output);
        assert_eq!(centres.len(), 1, "the dated leg draws its ring");
        let ring_top = centres[0].y - bar::RING_DIAMETER / 2.0;
        let ring_bottom = centres[0].y + bar::RING_DIAMETER / 2.0;
        assert!(
            ring_top - start > 8.0,
            "the ring sits below the 8 pt gap with its own padding: {start}, {ring_top}, {end}"
        );
        assert!(
            end - ring_bottom >= expiry_padding(true),
            "the row keeps its padding under the ring: {ring_bottom}, {end}, {ring_top}"
        );
        assert_eq!(expiry_padding(true), RING_PADDING);
        assert_eq!(expiry_padding(false), 0.0);
    }

    /// A bought option card's frame ends tighter at the bottom than the shared card frame, while a
    /// sold card keeps it, and the shared card frame itself is untouched.
    #[test]
    fn a_bought_option_card_tightens_only_its_bottom() {
        let shared = kit::card_frame(false).inner_margin;
        let sold = option_card_frame(true).inner_margin;
        let bought = option_card_frame(false).inner_margin;
        assert_eq!(sold, shared, "a sold card keeps the shared frame");
        assert_eq!(bought.left, shared.left);
        assert_eq!(bought.right, shared.right);
        assert_eq!(bought.top, shared.top);
        assert_eq!(bought.bottom, 8, "a bought card ends 8 pt from its content");
        assert!(
            bought.bottom < shared.bottom,
            "the bought bottom is tighter than the shared one"
        );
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

    /// An option in the money states how far, from the statement's own underlying price; its last
    /// price sits top-right on the name's line with the badge at the far left, and the gain or loss
    /// stands under the price.
    #[test]
    fn an_option_in_the_money_states_its_intrinsic_amount() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(15.42))],
            options: vec![call("NU", 15.0, 3.0, 1.0, 20, Some(2.0))],
            ..ParsedPositions::default()
        };
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in ["In the money", "ITM by $126.00", "$2.00", "-$300.00"] {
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
        let title = Screen::position_of(&output, "3 × NU 15 Call · Jan 21, 2027")
            .expect("the contract title");
        let moneyness = Screen::position_of(&output, "In the money").expect("the moneyness badge");
        let amount = Screen::position_of(&output, "$2.00").expect("the last price");
        let pnl = Screen::position_of(&output, "-$300.00").expect("the P&L");
        assert!(
            moneyness.x < title.x && (moneyness.y - title.y).abs() < 8.0,
            "the badge leads the name on its line: {moneyness:?}, {title:?}"
        );
        assert!(
            amount.y <= title.y + 1.0 && amount.x > title.x,
            "the price is top-aligned on the name's line, not floating lower: {title:?}, {amount:?}"
        );
        assert!(
            pnl.y > amount.y && pnl.x > title.x,
            "the P&L sits under the price: {amount:?}, {pnl:?}"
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

    /// The option header's second line carries the underlying and where it stands, under the name
    /// whose line starts with the moneyness badge and the contracts held.
    #[test]
    fn the_option_header_puts_the_badge_left_and_the_underlying_under_the_name() {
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
            "1 × ORCL 200 Put · Jan 21, 2027",
            "ORCL",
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
            "the side is the group's, not the card's: {words:?}"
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
        let badge = Screen::position_of(&output, "Out of the money").expect("the badge");
        let title =
            Screen::position_of(&output, "1 × ORCL 200 Put · Jan 21, 2027").expect("the name");
        let underlying = Screen::position_of(&output, "ORCL").expect("the underlying");
        let underlying_price = Screen::position_of(&output, "$250.00").expect("its price");
        let amount = Screen::position_of(&output, "$4.00").expect("the price");
        let pnl = Screen::position_of(&output, "-$300.00").expect("the P&L");
        assert!(
            badge.x < title.x && (badge.y - title.y).abs() < 8.0,
            "the badge leads the name: {badge:?}, {title:?}"
        );
        assert!(
            underlying.y > title.y
                && (underlying.y - underlying_price.y).abs() < 4.0
                && underlying_price.x > underlying.x,
            "the underlying and its price are on the second line: {title:?}, {underlying:?}, \
             {underlying_price:?}"
        );
        assert!(
            amount.y <= title.y + 1.0 && pnl.y > amount.y,
            "the amount is on the name's line with the P&L under it: {amount:?}, {pnl:?}"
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
        for expected in ["Near the strike", "ITM by $10.00", "Out of the money"] {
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
    /// account's cash, while each card says only its own need.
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
        for expected in ["Assignment $3,600.00", "Assignment $1,600.00"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is missing from its card: {words:?}"
            );
        }
        let per_card: Vec<&String> = words
            .iter()
            .filter(|word| word.starts_with("Assignment ") && !word.starts_with("Assignment cash"))
            .collect();
        assert_eq!(per_card.len(), 2, "{words:?}");
        for line in per_card {
            assert!(
                !line.contains("cash"),
                "the card states only its need: {line}"
            );
            assert!(!line.contains('%'), "the card states no percentage: {line}");
            assert!(
                !line.contains("short") && !line.contains("converted"),
                "the card states neither a shortfall nor a conversion: {line}"
            );
        }

        let mut short = nav();
        short.cash = Some(3_000.0);
        let words = Screen::words(&draw_options(&mut screen, &report, Some(&short)));
        assert!(
            words.iter().any(|word| word
                == "Assignment cash $5,200.00 of $3,000.00 cash · 100% · short $2,200.00"),
            "{words:?}"
        );
        assert!(
            words.iter().any(|word| word == "Assignment $3,600.00"),
            "the card keeps its own need when the cash is short: {words:?}"
        );

        let words = Screen::words(&draw_options(&mut screen, &report, None));
        assert!(
            words.iter().any(|word| word == "Assignment $3,600.00"),
            "the card states its need without a cash figure: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word.starts_with("Assignment cash")),
            "no summary without a cash figure: {words:?}"
        );
    }

    /// A put no rate converts is counted in the summary's line and draws its own line without a bar.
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
            words.iter().any(|word| word == "Assignment £1,000.00"),
            "the unconverted put keeps its own line: {words:?}"
        );
    }

    /// A USD option in a EUR account is converted into the cash's currency for the summary and its
    /// own bar, while its card still states the need in dollars.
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
                    &MarketPrices::default(),
                    "",
                    &mut OptionOrder::default(),
                    "",
                );
            });
        });
        let words = Screen::words(&output);
        for expected in [
            "Assignment $10,000.00",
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

    /// The per-card bar compares its need with the account's cash and turns amber when short; it is
    /// absent when the need cannot be converted or no cash is stated.
    #[test]
    fn the_per_card_bar_reads_the_account_cash() {
        let report = ParsedPositions {
            options: vec![put("NU", 18.0, 2.0, 20)],
            ..ParsedPositions::default()
        };
        let legs = derive::option_legs(
            &report,
            CashContext::new(Some(&nav()), None),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let (fraction, colour) = assignment_bar(&legs[0], CashContext::new(Some(&nav()), None))
            .expect("a converted need against stated cash");
        assert!((fraction - 0.09).abs() < 1e-9, "{fraction}");
        assert_eq!(colour, theme::UP);

        let mut short = nav();
        short.cash = Some(3_000.0);
        let short_legs = derive::option_legs(
            &report,
            CashContext::new(Some(&short), None),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        let (fraction, colour) =
            assignment_bar(&short_legs[0], CashContext::new(Some(&short), None))
                .expect("a converted need against short cash");
        assert!((fraction - 1.0).abs() < 1e-9, "{fraction}");
        assert_eq!(colour, kit::ORANGE);

        assert!(assignment_bar(&legs[0], CashContext::default()).is_none());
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

    /// The expiry label and ring, and the moneyness tones by side: a sold contract is red in the
    /// money and green out of it, a bought one the other way round, and both are amber near the
    /// strike.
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
        let output = draw_options(&mut screen, &report, None);
        let words = Screen::words(&output);
        for expected in [
            "Bought options",
            "2 × NU 15 Call · Jan 15, 2027",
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
            pnl.y > price.y,
            "the P&L sits under the price: {price:?}, {pnl:?}"
        );
        assert!(
            !words.iter().any(|word| word == "Mark price"),
            "the bought card never says Mark price: {words:?}"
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
        let sold =
            Screen::position_of(&output, "1 × NU 18 Call · Jan 21, 2027").expect("the sold card");
        let bought_heading =
            Screen::position_of(&output, "Bought options").expect("the bought group");
        let bought_card = Screen::position_of(&output, "1 × SOFI 15 Call · Jan 15, 2027")
            .expect("the bought card");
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

    /// A quote-derived ITM amount states the same figure as the statement's own mark and carries no
    /// marker saying where the price came from: the dashboard's single note covers it.
    #[test]
    fn a_quote_priced_itm_amount_carries_no_quote_mark() {
        let report = ParsedPositions {
            options: vec![put("ORCL", 200.0, 2.0, 40)],
            ..ParsedPositions::default()
        };
        let live = std::collections::HashMap::from([("ORCL".to_owned(), 150.0)]);
        let mut screen = Screen::new(vec2(1200.0, 760.0));
        let words = Screen::words(&draw_options_with_marks(&mut screen, &report, None, &live));
        assert!(
            words.iter().any(|word| word == "ITM by $10,000.00"),
            "{words:?}"
        );
        assert!(!words.iter().any(|word| word == "· quote"), "{words:?}");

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
        assert!(
            words.iter().any(|word| word == "ITM by $8,000.00"),
            "{words:?}"
        );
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
    #[test]
    fn a_dial_reads_the_value_over_what_it_spans_and_clamps() {
        assert_eq!(dial_reading(0.5, 1.0), Some(0.5));
        assert_eq!(dial_reading(-0.5, 1.0), Some(-0.5));
        assert_eq!(dial_reading(2.0, 1.0), Some(1.0));
        assert_eq!(dial_reading(-2.0, 1.0), Some(-1.0));
        assert_eq!(dial_reading(0.1, 0.0), None, "no span, no reading");
    }

    /// Gamma, theta and vega's dials span the contract's peak at its strike, read from the chain's
    /// volatility; a contract without one has no span.
    #[test]
    fn a_leg_spans_its_peak_greeks_from_the_chain() {
        let report = ParsedPositions {
            positions: vec![stock("NU", 300.0, 12.0, Some(14.0))],
            options: vec![call("NU", 18.0, 3.0, 6.5, 20, None)],
            ..ParsedPositions::default()
        };
        let vols = std::collections::HashMap::from([("NU270115C00018000".to_owned(), 0.42)]);
        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &vols,
            &MarketPrices::default(),
        );
        let span = legs[0]
            .span
            .expect("a span for a contract with a volatility");
        let greeks = legs[0].greeks.expect("its greeks");
        for peak in [span.gamma, span.theta, span.vega] {
            assert!(peak > 0.0, "a dial spans a positive peak: {peak}");
        }
        assert!(
            dial_reading(greeks.vega, span.vega).is_some(),
            "a reading against the span"
        );

        let legs = derive::option_legs(
            &report,
            CashContext::default(),
            at(0),
            &std::collections::HashMap::new(),
            &MarketPrices::default(),
        );
        assert!(
            legs[0].span.is_none(),
            "no volatility, no peak to read against"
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
