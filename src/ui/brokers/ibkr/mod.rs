//! IBKR's page in the Broker section: the account and what it last did, the shares it holds, and the
//! option legs it sold or holds long with the contracts it closed. The page is three tabs, so a
//! person reads one part at a time instead of scrolling through all of it. The Flex query id and
//! token it is read with, and the steps that find both on IBKR's site, are in Settings ▸ Brokers.
//! Read-only: a chart of one of those stocks draws a line at what it cost, and nothing here places
//! an order.
//!
//! The statement lives in `host::ibkr`, which owns the fetch, the statement last read and the token
//! in the Keychain.

mod account;
mod activity;
mod bar;
mod cards;
mod data;
mod data_table;
mod derive;
mod expiries;
mod not_charted;
mod quotes;
mod rule_editor;
mod table_cache;
mod text;

use super::{
    Broker, BrokerQuotes, CARDS_CONTENT_MAX_WIDTH, CONTENT_MAX_WIDTH, PAGE_MARGIN, centred_at,
};
use crate::clock::now_ms;
use crate::host::ibkr::{IbkrHost, IbkrSnapshot};
use crate::i18n::{tr, tr_c};
use crate::ui::icons::Icon;
use crate::ui::kit::time_text::relative_time;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use degenview_broker_core::ParsedPositions;
use eframe::egui::{self, ScrollArea, Ui};
use std::collections::HashMap;

/// Which of the page's tabs is drawn: the account and what it last did, the shares, or the options.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub(super) enum Tab {
    #[default]
    Account,
    Shares,
    Options,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Self::Account => tr!("Account"),
            // The tab's name, not the share count a card's caption reads.
            Self::Shares => tr_c!("broker page tab", "Shares"),
            Self::Options => tr!("Options"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Account => Icon::Banknote,
            Self::Shares => Icon::Layers,
            Self::Options => Icon::SplitColumns,
        }
    }
}

/// What the page keeps between frames: which tab is showing, the search over its cards, the Expiries
/// range and the Recent activity filter.
pub(super) struct Ibkr {
    id: u64,
    /// The tab in front. A fresh tab opens on the account, and the choice is kept with the window.
    tab: Tab,
    /// Whether the rows the statement carried that no chart takes are unfolded.
    skips_open: bool,
    /// Which section the data panel's table shows.
    data: data::DataState,
    /// The rules a chart draws from the statement.
    rules: rule_editor::RulesState,
    /// Measured table layouts, kept while the statement does not change.
    tables: table_cache::TableCache,
    /// The search over the shares' tickers and names.
    shares_filter: String,
    /// The search over the options' underlyings.
    options_filter: String,
    /// How far ahead the Expiries table looks.
    expiries: expiries::Range,
    /// Which fills Recent activity lists.
    activity: activity::Filter,
    /// Whether the options are risk-first or soonest first.
    options_order: cards::OptionOrder,
}

impl Ibkr {
    pub(super) fn new(id: u64) -> Self {
        Self {
            id,
            tab: Tab::default(),
            skips_open: false,
            data: data::DataState::default(),
            rules: rule_editor::RulesState::default(),
            tables: table_cache::TableCache::default(),
            shares_filter: String::new(),
            options_filter: String::new(),
            expiries: expiries::Range::default(),
            activity: activity::Filter::default(),
            options_order: cards::OptionOrder::default(),
        }
    }

    /// Shows a tab directly rather than clicking its title: a test or a picture asks for one.
    #[cfg(test)]
    pub(super) fn select(&mut self, tab: Tab) {
        self.tab = tab;
    }

    /// Draws the page. Returns whether the empty state's Open Settings button was clicked.
    pub(super) fn page(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        host: &mut IbkrHost,
        broker: Broker,
        quotes: &BrokerQuotes,
    ) -> bool {
        // Every USD option underlying is asked for on every frame the page draws; the demand is
        // leased, so a tab left in the background stops costing requests by itself.
        quotes::demand(snapshot.positions.as_deref(), quotes);
        // The chains behind the option cards' greeks, asked for only while the page draws.
        host.demand_chains();
        // The cards pages use the wider column that fits three cards on a wide window; the account
        // keeps the readable one.
        let page_width = match self.tab {
            Tab::Account => CONTENT_MAX_WIDTH,
            Tab::Shares | Tab::Options => CARDS_CONTENT_MAX_WIDTH,
        };
        if let Some(problem) = snapshot.problem.clone() {
            egui::Panel::top(egui::Id::unique(("ibkr-problem", self.id)))
                .frame(
                    egui::Frame::new()
                        .fill(theme::background())
                        .inner_margin(egui::Margin {
                            left: 16,
                            right: 16,
                            top: 12,
                            bottom: 0,
                        }),
                )
                .show(ui, |ui| {
                    centred_at(ui, page_width, |ui| {
                        kit::notice_card(
                            ui,
                            Icon::TriangleFill,
                            kit::ORANGE,
                            tr!("The statement could not be read"),
                            Some(&problem),
                            None,
                        );
                    });
                });
        }

        let mut open_settings = false;
        let mut data_change = None;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::background())
                    .inner_margin(egui::Margin::same(8)),
            )
            .show(ui, |ui| {
                // The heading and the tabs stay above the scroll area, so changing tab never means
                // scrolling back up; each tab keeps its own scroll position.
                centred_at(ui, page_width, |ui| self.header(ui, snapshot, broker));
                ScrollArea::vertical()
                    .id_salt(("ibkr-page", self.id, self.tab))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        centred_at(ui, page_width, |ui| {
                            let (opened, change) = self.body(ui, snapshot, quotes);
                            open_settings = opened;
                            data_change = change;
                        });
                    });
            });
        if let Some(change) = data_change {
            host.set_column_choices(&change.section, change.choices);
        }
        if let Some(rules) =
            rule_editor::show(ui.ctx(), &mut self.rules, snapshot.report.as_deref())
        {
            host.set_rules(rules);
        }
        open_settings
    }

    /// The page's heading, the Rules button and the tab bar, above the scrolling content.
    fn header(&mut self, ui: &mut Ui, snapshot: &IbkrSnapshot, broker: Broker) {
        ui.add_space(PAGE_MARGIN);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(kit::text(
            broker.name(),
            size::TITLE2,
            kit::BOLD,
            theme::text_primary(),
        ));
        ui.add_space(4.0);
        ui.label(kit::text(
            statement_note(snapshot),
            size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::push_button(ui, Some(Icon::Sliders), tr!("Rules"), true).clicked() {
                    self.rules.open(snapshot);
                }
            });
        });
        if snapshot.positions.is_some() {
            ui.add_space(8.0);
            tabs(ui, &mut self.tab, self.id);
            ui.add_space(4.0);
        }
    }

    /// The selected tab. Returns whether Open Settings was clicked and the column choices the raw
    /// query panel changed.
    fn body(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        quotes: &BrokerQuotes,
    ) -> (bool, Option<data::DataChange>) {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(8.0);
        let Some(report) = snapshot.positions.as_deref() else {
            return (empty_statement(ui), None);
        };
        match self.tab {
            Tab::Account => self.account_tab(ui, snapshot, report),
            Tab::Shares => {
                self.shares_tab(ui, snapshot, report, quotes);
                (false, None)
            }
            Tab::Options => {
                self.options_tab(ui, snapshot, report, quotes);
                (false, None)
            }
        }
    }

    /// The account's own tab: what it was worth, the fills it last made, the rows no chart takes and
    /// the raw query panel at the foot.
    fn account_tab(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        report: &ParsedPositions,
    ) -> (bool, Option<data::DataChange>) {
        let now = now_ms();
        account::card(ui, snapshot, now);
        if !holds_anything(report, now) {
            ui.add_space(18.0);
            cards::empty(ui, report);
        }
        ui.add_space(18.0);
        activity::section(ui, report, &mut self.activity);
        if !report.skipped.is_empty() || report.unreadable > 0 {
            ui.add_space(18.0);
            not_charted::section(ui, report, &mut self.skips_open);
        }
        ui.add_space(18.0);
        let change = data::panel(ui, snapshot, &mut self.data, &mut self.tables);
        (false, change)
    }

    /// The share holdings, with the search over their tickers and names.
    fn shares_tab(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        report: &ParsedPositions,
        quotes: &BrokerQuotes,
    ) {
        let (_, market, stale_tip) = prices(snapshot, report, quotes);
        if derive::share_cards(report, &market.tickers, &market.chain_tickers).is_empty() {
            cards::empty_tab(ui, report, cards::Holding::Shares);
            return;
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            kit::search_field(
                ui,
                ui.scope_id().with(("ibkr-shares-filter", self.id)),
                &mut self.shares_filter,
                tr!("Filter shares"),
                220.0,
            );
        });
        ui.add_space(8.0);
        cards::shares_section(
            ui,
            report,
            report.nav.as_ref(),
            &self.shares_filter,
            &market,
            &stale_tip,
        );
    }

    /// The option legs — sold and bought — with the contracts expiring soonest and the ones the
    /// statement closed under them.
    fn options_tab(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        report: &ParsedPositions,
        quotes: &BrokerQuotes,
    ) {
        let (cash, market, stale_tip) = prices(snapshot, report, quotes);
        let now = now_ms();
        // Whether any leg exists needs no chain: the model runs once, in the cards below.
        let has_legs = !derive::option_legs(
            report,
            cash,
            now,
            &HashMap::new(),
            &derive::MarketPrices::default(),
        )
        .is_empty();
        if !has_legs {
            cards::empty_tab(ui, report, cards::Holding::Options);
            ui.add_space(18.0);
            activity::closed_section(ui, report);
            return;
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            kit::search_field(
                ui,
                ui.scope_id().with(("ibkr-options-filter", self.id)),
                &mut self.options_filter,
                tr!("Filter options"),
                220.0,
            );
        });
        ui.add_space(8.0);
        cards::options_section(
            ui,
            report,
            cash,
            now,
            snapshot.implied_vols.as_ref(),
            &market,
            &self.options_filter,
            &mut self.options_order,
            &stale_tip,
        );
        ui.add_space(18.0);
        if expiries::section(ui, report, cash, now, &market, &mut self.expiries) {
            ui.add_space(18.0);
        }
        activity::closed_section(ui, report);
    }
}

/// The page's tabs: the account and what it last did, the shares, the options.
fn tabs(ui: &mut Ui, selected: &mut Tab, id: u64) {
    let items = [Tab::Account, Tab::Shares, Tab::Options].map(|tab| kit::TabItem {
        value: tab,
        title: tab.title(),
        icon: tab.icon(),
        count: 0,
    });
    kit::tab_bar_regular(ui, egui::Id::unique(("ibkr-tabs", id)), &items, selected);
}

/// Whether the statement holds any share group or option leg: what tells the Account tab that it is
/// the one to explain a query with no holdings.
fn holds_anything(report: &ParsedPositions, now: i64) -> bool {
    !derive::share_cards(report, &HashMap::new(), &HashMap::new()).is_empty()
        || !derive::option_legs(
            report,
            derive::CashContext::default(),
            now,
            &HashMap::new(),
            &derive::MarketPrices::default(),
        )
        .is_empty()
}

/// What a positions tab reads from the app's feeds: the account's cash, the live and chain prices,
/// and the sentence for a statement mark's age.
fn prices<'a>(
    snapshot: &'a IbkrSnapshot,
    report: &'a ParsedPositions,
    quotes: &BrokerQuotes,
) -> (derive::CashContext<'a>, derive::MarketPrices, String) {
    let cash = derive::CashContext::new(
        report.nav.as_ref(),
        snapshot.nav_usd.as_ref().map(|usd| usd.rate),
    );
    let live = quotes::live(report, quotes.book(), quotes.sources());
    let market = derive::MarketPrices {
        tickers: live.tickers,
        contracts: live.contracts,
        chain_tickers: (*snapshot.chain_underlyings).clone(),
        chain_contracts: (*snapshot.option_prices).clone(),
    };
    let stale_tip = match snapshot.read_at {
        Some(read_at) => tr!(
            "The statement's mark, read {when}.",
            when = relative_time(now_ms(), read_at)
        ),
        None => tr!("The statement's mark.").to_owned(),
    };
    (cash, market, stale_tip)
}

/// The page before a statement has been read: what to set up, and the way into Settings.
fn empty_statement(ui: &mut Ui) -> bool {
    let area = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 220.0));
    kit::empty_state(
        ui,
        area,
        Icon::Briefcase,
        tr!("No statement yet"),
        tr!(
            "Set the Flex query id and the Flex token in Settings ▸ Brokers, then refresh. \
             The positions and the fills of the statement appear here, and charts of those \
             stocks draw a line at what they cost."
        ),
    );
    ui.advance_cursor_after_rect(area);
    ui.add_space(8.0);
    let mut open_settings = false;
    ui.vertical_centered(|ui| {
        if kit::push_button(ui, None, tr!("Open Settings"), true).clicked() {
            open_settings = true;
        }
    });
    open_settings
}

/// What the bar's Refresh button says it will do: the statement is IBKR's, and the two settings it
/// is read with are its Flex ones.
pub(super) fn refresh_tip(snapshot: &IbkrSnapshot) -> String {
    if snapshot.is_connected() {
        tr!("Ask IBKR for the Flex statement again").to_owned()
    } else {
        tr!("Set the Flex query id and the token in Settings first").to_owned()
    }
}

/// The line under the heading: which account the statement is for. One being fetched says so,
/// since IBKR can take half a minute to build one; the account's value card states how old the
/// statement is.
fn statement_note(snapshot: &IbkrSnapshot) -> String {
    if snapshot.reading {
        return tr!("Reading the statement…").to_owned();
    }
    let Some(report) = &snapshot.positions else {
        return if snapshot.is_connected() {
            tr!("Refresh to read the statement.").to_owned()
        } else {
            tr!("No statement has been read yet.").to_owned()
        };
    };
    match report.account() {
        Some(account) => account.to_owned(),
        None => tr!("Statement read.").to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_statement_never_read_asks_for_the_query_id_and_the_token() {
        assert_eq!(
            statement_note(&IbkrSnapshot::default()),
            tr!("No statement has been read yet.")
        );
        let ready = IbkrSnapshot {
            query_id: "123456".to_owned(),
            token_saved: true,
            ..IbkrSnapshot::default()
        };
        assert_eq!(
            statement_note(&ready),
            tr!("Refresh to read the statement.")
        );
    }

    #[test]
    fn a_statement_being_read_says_so_rather_than_how_old_the_last_one_is() {
        let snapshot = IbkrSnapshot {
            reading: true,
            read_at: Some(now_ms()),
            ..IbkrSnapshot::default()
        };
        assert_eq!(statement_note(&snapshot), tr!("Reading the statement…"));
    }
}
