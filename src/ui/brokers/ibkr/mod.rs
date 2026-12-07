//! IBKR's page in the Broker section: what the account was worth, the statement it last sent and
//! the tables it fills. The Flex query id and token it is read with, and the steps that find both
//! on IBKR's site, are in Settings ▸ Brokers. Read-only: the page states the account's value, lists
//! what it holds, the options it is still short and the fills it made, and a chart of one of those
//! stocks draws a line at what it cost. Nothing here places an order.
//!
//! The statement lives in `host::ibkr`, which owns the fetch, the statement last read and the token
//! in the Keychain.

mod account;
mod activity;
mod attention;
mod bonds;
mod cards;
mod data;
mod data_table;
mod derive;
mod detail;
mod expiries;
mod not_charted;
mod option_fills;
mod positions;
mod rule_editor;
mod sold_options;
mod table_cache;
mod trades;
mod view_editor;
mod views;

use super::{Broker, PAGE_MARGIN, centred};
use crate::clock::now_ms;
use crate::host::ibkr::{IbkrHost, IbkrSnapshot};
use crate::i18n::tr;
use crate::model::broker_views::ViewId;
use crate::service::notify::Notify;
use crate::ui::icons::Icon;
use crate::ui::kit::{self, size};
use crate::ui::theme;
use eframe::egui::{self, ScrollArea, Ui};

/// How the positions section is drawn: cards, or the saved tables the page has always shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PositionsMode {
    #[default]
    Cards,
    Tables,
}

/// What the page keeps between frames: how the positions are drawn, the search over the cards, the
/// Expiries range and the Recent activity filter.
pub(super) struct Ibkr {
    id: u64,
    /// Whether the rows the statement carried that no chart takes are unfolded.
    skips_open: bool,
    /// Which section the data panel's table shows.
    data: data::DataState,
    /// Which tables the page shows, their order and their names.
    views: view_editor::ViewsState,
    /// The rules a chart draws from the statement.
    rules: rule_editor::RulesState,
    /// Measured table layouts, kept while the statement does not change.
    tables: table_cache::TableCache,
    /// Cards, or the saved tables behind them.
    positions: PositionsMode,
    /// The search over the cards' tickers and names.
    filter: String,
    /// How far ahead the Expiries table looks.
    expiries: expiries::Range,
    /// Which fills Recent activity lists.
    activity: activity::Filter,
    /// The card whose detail sheet is open.
    detail: Option<derive::CardId>,
}

impl Ibkr {
    pub(super) fn new(id: u64) -> Self {
        Self {
            id,
            skips_open: false,
            data: data::DataState::default(),
            views: view_editor::ViewsState::default(),
            rules: rule_editor::RulesState::default(),
            tables: table_cache::TableCache::default(),
            positions: PositionsMode::default(),
            filter: String::new(),
            expiries: expiries::Range::default(),
            activity: activity::Filter::default(),
            detail: None,
        }
    }

    /// Draws the page. Returns whether the empty state's Open Settings button was clicked.
    pub(super) fn page(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        host: &mut IbkrHost,
        broker: Broker,
    ) -> bool {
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
                            let (opened, change) = self.body(ui, snapshot, broker, host);
                            open_settings = opened;
                            data_change = change;
                        });
                    });
            });
        if let Some(change) = data_change {
            host.set_column_choices(&change.section, change.choices);
        }
        if let Some(views) = view_editor::show(ui.ctx(), &mut self.views) {
            host.set_views(views);
        }
        if let Some(rules) =
            rule_editor::show(ui.ctx(), &mut self.rules, snapshot.report.as_deref())
        {
            host.set_rules(rules);
        }
        if let Some(id) = self.detail.clone() {
            match detail::show(ui.ctx(), snapshot, &id) {
                Some(detail::Outcome::Close) => self.detail = None,
                Some(detail::Outcome::ShowTables) => {
                    self.positions = PositionsMode::Tables;
                    self.detail = None;
                }
                None => {}
            }
        }
        open_settings
    }

    /// The page, from its heading down: the cockpit (the account's statement value, what needs
    /// attention, the holdings as cards and the options about to expire), then what the statement
    /// last did, then the raw query panel at the foot. Returns whether Open Settings was clicked
    /// and the column choices the sheet changed.
    fn body(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        broker: Broker,
        host: &mut IbkrHost,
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
                if kit::push_button(ui, Some(Icon::Sliders), tr!("Views"), true).clicked() {
                    self.views.open(snapshot);
                }
            });
        });
        ui.add_space(8.0);
        let mut open_settings = false;
        let now = now_ms();
        if let Some(report) = &snapshot.positions {
            account::card(ui, snapshot, now);
            ui.add_space(18.0);
            if let Some(outcome) =
                attention::card(ui, report, report.nav.as_ref(), snapshot.read_at, now)
            {
                ui.add_space(18.0);
                match outcome {
                    attention::Outcome::ShowTables => self.positions = PositionsMode::Tables,
                    attention::Outcome::Refresh => {
                        host.refresh(Notify::from(ui.ctx()));
                        ui.ctx().request_repaint();
                    }
                }
            }
            self.positions_section(ui, snapshot, report, now);
            ui.add_space(18.0);
            if expiries::section(ui, report, report.nav.as_ref(), now, &mut self.expiries) {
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

        // What the query carried, at the foot of the page: a section the typed tables do not read
        // still has its own table here, and the whole panel folds away like its sections.
        ui.add_space(18.0);
        let change = data::panel(ui, snapshot, &mut self.data, &mut self.tables);
        (open_settings, change)
    }

    /// The holdings, as cards or as the saved tables, under the heading with the search and the
    /// toggle that choose between them.
    fn positions_section(
        &mut self,
        ui: &mut Ui,
        snapshot: &IbkrSnapshot,
        report: &degenview_broker_core::ParsedPositions,
        now: i64,
    ) {
        ui.horizontal(|ui| {
            ui.label(kit::text(
                tr!("Your positions"),
                15.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                kit::segmented(
                    ui,
                    ui.scope_id().with("ibkr-positions-mode"),
                    &[
                        (PositionsMode::Cards, tr!("Cards")),
                        (PositionsMode::Tables, tr!("Tables")),
                    ],
                    &mut self.positions,
                );
            });
        });
        ui.add_space(4.0);
        match self.positions {
            PositionsMode::Cards => {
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
                if derive::cards(report).is_empty() {
                    positions::empty(ui, report);
                } else {
                    cards::draw(
                        ui,
                        report,
                        report.nav.as_ref(),
                        now,
                        &self.filter,
                        &mut self.detail,
                    );
                }
            }
            PositionsMode::Tables => {
                ui.add_space(4.0);
                views::page(ui, snapshot, report, &mut self.tables);
                if snapshot.views.shown(ViewId::Trades) {
                    trades::notes(ui, report);
                }
            }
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
