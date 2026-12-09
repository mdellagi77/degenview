//! IBKR's page in the Broker section: what the account was worth and its year to date, the shares
//! it holds and the option legs it sold or holds long, and the fills it made. The Flex query id and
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

use super::{Broker, BrokerQuotes, PAGE_MARGIN, centred};
use crate::clock::now_ms;
use crate::host::ibkr::{IbkrHost, IbkrSnapshot};
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::kit::time_text::relative_time;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use eframe::egui::{self, ScrollArea, Ui};

/// What the page keeps between frames: the search over the cards, the Expiries range and the
/// Recent activity filter.
pub(super) struct Ibkr {
    id: u64,
    /// Whether the rows the statement carried that no chart takes are unfolded.
    skips_open: bool,
    /// Which section the data panel's table shows.
    data: data::DataState,
    /// The rules a chart draws from the statement.
    rules: rule_editor::RulesState,
    /// Measured table layouts, kept while the statement does not change.
    tables: table_cache::TableCache,
    /// The search over the cards' tickers and names.
    filter: String,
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
            skips_open: false,
            data: data::DataState::default(),
            rules: rule_editor::RulesState::default(),
            tables: table_cache::TableCache::default(),
            filter: String::new(),
            expiries: expiries::Range::default(),
            activity: activity::Filter::default(),
            options_order: cards::OptionOrder::default(),
        }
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
                    centred(ui, |ui| {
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
                ScrollArea::vertical()
                    .id_salt(("ibkr-page", self.id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        centred(ui, |ui| {
                            let (opened, change) = self.body(ui, snapshot, broker, quotes);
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

    /// The page, from its heading down: the cockpit (the account's statement value, the shares and
    /// the options as two dashboards), then what the statement last did, then the raw query panel
    /// at the foot. Returns whether Open Settings was clicked and the column choices the sheet
    /// changed.
    fn body(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        broker: Broker,
        quotes: &BrokerQuotes,
    ) -> (bool, Option<data::DataChange>) {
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
        ui.add_space(8.0);
        let mut open_settings = false;
        let now = now_ms();
        if let Some(report) = &snapshot.positions {
            let cash = derive::CashContext::new(
                report.nav.as_ref(),
                snapshot.nav_usd.as_ref().map(|usd| usd.rate),
            );
            account::card(ui, snapshot, now);
            ui.add_space(18.0);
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
                    when = relative_time(now, read_at)
                ),
                None => tr!("The statement's mark.").to_owned(),
            };
            let implied_vols = snapshot.implied_vols.as_ref();
            self.positions_section(ui, report, cash, &market, implied_vols, &stale_tip, now);
            ui.add_space(18.0);
            // The Expiries table names no greeks: it reads the legs without a chain's volatility,
            // so a frame pays for the model once, where the cards show it.
            if expiries::section(ui, report, cash, now, &market, &mut self.expiries) {
                ui.add_space(18.0);
            }
            activity::section(ui, report, &mut self.activity);
            if !report.skipped.is_empty() || report.unreadable > 0 {
                ui.add_space(18.0);
                not_charted::section(ui, report, &mut self.skips_open);
            }
        } else {
            let area =
                egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 220.0));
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
            ui.vertical_centered(|ui| {
                if kit::push_button(ui, None, tr!("Open Settings"), true).clicked() {
                    open_settings = true;
                }
            });
        }

        // What the query carried, at the foot of the page: a section the cards do not read
        // still has its own table here, and the whole panel folds away like its sections.
        ui.add_space(18.0);
        let change = data::panel(ui, snapshot, &mut self.data, &mut self.tables);
        (open_settings, change)
    }

    /// The holdings, as two dashboards under one search: the shares, then the options.
    fn positions_section(
        &mut self,
        ui: &mut Ui,
        report: &degenview_broker_core::ParsedPositions,
        cash: derive::CashContext,
        market: &derive::MarketPrices,
        implied_vols: &std::collections::HashMap<String, f64>,
        stale_tip: &str,
        now: i64,
    ) {
        ui.label(kit::text(
            tr!("Your positions"),
            15.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            kit::search_field(
                ui,
                ui.scope_id().with("ibkr-holdings-filter"),
                &mut self.filter,
                tr!("Filter holdings"),
                220.0,
            );
        });
        ui.add_space(8.0);
        let has_shares =
            !derive::share_cards(report, &market.tickers, &market.chain_tickers).is_empty();
        // Whether any leg exists needs no chain: the model runs once, in the cards below.
        let has_options = !derive::option_legs(
            report,
            cash,
            now,
            &std::collections::HashMap::new(),
            &derive::MarketPrices::default(),
        )
        .is_empty();
        if !has_shares && !has_options {
            cards::empty(ui, report);
            return;
        }
        if has_shares {
            cards::shares_section(
                ui,
                report,
                report.nav.as_ref(),
                &self.filter,
                market,
                stale_tip,
            );
        }
        if has_shares && has_options {
            ui.add_space(18.0);
        }
        if has_options {
            cards::options_section(
                ui,
                report,
                cash,
                now,
                implied_vols,
                market,
                &self.filter,
                &mut self.options_order,
                stale_tip,
            );
        }
    }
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
