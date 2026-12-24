//! The Broker tab: the brokers whose statements this app can read, the one picked, and the page its
//! statement is read on. What the account holds and the fills it made; a chart of one of those
//! stocks draws a line at what it cost. The Flex query id and token the statement is read with are
//! entered in Settings ▸ Brokers. Read-only: nothing here places an order.
//!
//! One broker that is set up is not a choice: the tab opens its page ([`ibkr`] for IBKR) directly.
//! The picker ([`picker`]) is for a broker not set up yet, and for a second broker a later version
//! offers, where a pick shows that broker's page. The statement itself lives in `host::ibkr`, which
//! owns the fetch, the statement last read and the token in the Keychain.
//!
//! Not `ui::broker`, the live-trading panel: this section only reads a broker's records.

mod ibkr;
pub(crate) mod logo;
mod picker;

use crate::host::ibkr::{IbkrHost, IbkrSnapshot};
use crate::i18n::tr;
use crate::service::notify::Notify;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::theme;
use degenview_market_core::DataSource;
use eframe::egui::{self, Ui, UiBuilder};

/// The width a page keeps its content in, so a wide window keeps a readable line length.
pub(crate) const CONTENT_MAX_WIDTH: f32 = 1120.0;
/// The width the cards pages keep their content in: enough for three cards across on a wide window.
pub(crate) const CARDS_CONTENT_MAX_WIDTH: f32 = 1680.0;
/// The room a page keeps beside its content.
const PAGE_MARGIN: f32 = 16.0;

/// A broker the app reads statements from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Broker {
    InteractiveBrokers,
}

impl Broker {
    /// Every broker offered, in the order the picker lists them.
    pub const ALL: [Self; 1] = [Self::InteractiveBrokers];

    /// Its name, as the broker writes it: a brand, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::InteractiveBrokers => "Interactive Brokers",
        }
    }
}

/// What the tab asks the app to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrokerTabAction {
    /// The empty state's Open Settings: show the page the statement is set up on.
    OpenSettings,
    /// The tab was opened again, or its window regained the focus, and a statement is due: ask IBKR
    /// again through the host's own refresh path.
    Refresh,
}

/// Which of the tab's two views is drawn: the brokers to pick from, or the page of the one picked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum View {
    Picker,
    Page(Broker),
}

/// What the tab's buttons ask for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BarAction {
    Back,
    Refresh,
}

type BarItem = kit::bar::Item<BarAction, ()>;
type BarButton = kit::bar::Button<BarAction, ()>;

/// The quote sources the Broker page asks for an option underlying's price, in the order their
/// prices are preferred.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum QuoteSources {
    /// Interactive Brokers leads, Alpaca's keys are saved, and Yahoo fills a gap.
    IbkrThenAlpacaThenYahoo,
    /// Interactive Brokers leads, and Yahoo fills a gap.
    IbkrThenYahoo,
    /// Alpaca's keys are saved: its price leads, and Yahoo fills a gap. Kept for the quote tests
    /// and any caller that has no IBKR connection to prefer.
    #[allow(dead_code)]
    AlpacaThenYahoo,
    /// No Alpaca key: Yahoo alone.
    #[default]
    Yahoo,
}

impl QuoteSources {
    /// The sources to ask for shares and option underlyings, best first.
    pub(super) fn all(self) -> &'static [DataSource] {
        match self {
            Self::IbkrThenAlpacaThenYahoo => {
                &[DataSource::Ibkr, DataSource::Alpaca, DataSource::Yahoo]
            }
            Self::IbkrThenYahoo => &[DataSource::Ibkr, DataSource::Yahoo],
            Self::AlpacaThenYahoo => &[DataSource::Alpaca, DataSource::Yahoo],
            Self::Yahoo => &[DataSource::Yahoo],
        }
    }

    /// The sources to ask for option contracts: Interactive Brokers serves options as it does
    /// shares, so the same list, best first.
    pub(super) fn contracts(self) -> &'static [DataSource] {
        self.all()
    }
}

/// The app's live prices as the Broker page reads them: the shared quote book, the coordinator
/// that asks for every USD option underlying, and the sources it prefers. A tab built without
/// them — a test, a picture — reads the statement alone.
#[derive(Clone, Default)]
pub struct BrokerQuotes {
    book: WatchlistQuoteBook,
    coordinator: Option<WatchlistQuoteCoordinator>,
    sources: QuoteSources,
}

impl BrokerQuotes {
    /// No quote access: the page states only what the statement carries.
    pub fn none() -> Self {
        Self::default()
    }

    /// A book of prices without a coordinator: what a gallery or a unit test hands the page. It
    /// prefers Yahoo alone, so a test never depends on the developer's saved Alpaca keys.
    pub fn from_book(book: WatchlistQuoteBook) -> Self {
        Self {
            book,
            coordinator: None,
            sources: QuoteSources::Yahoo,
        }
    }

    /// The app's own feed: the book the coordinator writes and the coordinator that asks for every
    /// USD option underlying. Interactive Brokers' price leads, Alpaca's follows when its keys are
    /// saved, and Yahoo fills a gap.
    pub fn live(book: WatchlistQuoteBook, coordinator: WatchlistQuoteCoordinator) -> Self {
        Self {
            coordinator: Some(coordinator),
            sources: if crate::service::keychain::api_keys::alpaca_configured() {
                QuoteSources::IbkrThenAlpacaThenYahoo
            } else {
                QuoteSources::IbkrThenYahoo
            },
            ..Self::from_book(book)
        }
    }

    /// The prices themselves, for the page's live marks.
    pub(super) fn book(&self) -> &WatchlistQuoteBook {
        &self.book
    }

    /// The feed's coordinator, when one is there to ask.
    pub(super) fn coordinator(&self) -> Option<&WatchlistQuoteCoordinator> {
        self.coordinator.as_ref()
    }

    /// The sources the page asks for an option underlying's price, best first.
    pub(super) fn sources(&self) -> QuoteSources {
        self.sources
    }
}

/// Per-window state for the Broker tab: which view is shown, and the forms of the page it opened
/// onto. The statement, the token and what went wrong stay in the host.
pub struct BrokerTab {
    id: u64,
    view: View,
    /// Whether the first frame has chosen between the picker and the one broker's page.
    started: bool,
    /// The frame the tab was last drawn in, and whether its window had the focus then: what tells an
    /// activation or a regained focus from the next frame of the same showing.
    last_frame: Option<u64>,
    was_focused: bool,
    /// The app's live prices, when the tab has them: moneyness for every USD option underlying.
    quotes: BrokerQuotes,
    ibkr: ibkr::Ibkr,
}

impl BrokerTab {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            view: View::Picker,
            started: false,
            last_frame: None,
            was_focused: false,
            quotes: BrokerQuotes::none(),
            ibkr: ibkr::Ibkr::new(id),
        }
    }

    /// Hands the tab the app's quote feed. A tab that is not handed one reads only the statement.
    pub fn set_quotes(&mut self, quotes: BrokerQuotes) {
        self.quotes = quotes;
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> String {
        tr!("Broker").to_owned()
    }

    pub fn ui(&mut self, ui: &mut Ui, host: &mut IbkrHost) -> Option<BrokerTabAction> {
        let ctx = ui.ctx().clone();
        let snapshot = host.snapshot();
        let frame = ctx.cumulative_frame_nr();
        let focused = ctx.input(|input| input.viewport().focused == Some(true));
        let activated = self.note_shown(frame, focused);
        if !self.started {
            self.started = true;
            if self.view == View::Picker {
                self.view = initial_view(&snapshot);
            }
        }
        let mut back = false;
        let mut refresh = false;
        let mut open_settings = false;
        egui::Panel::top(egui::Id::unique(("broker-bar", self.id)))
            .exact_size(kit::bar::HEIGHT)
            .frame(egui::Frame::new().fill(theme::chrome()))
            .show(ui, |ui| {
                let (left, right) = bar_items(self.view, &snapshot);
                let actions = kit::bar::show(ui, &left, &right, |_, _, _, _| {});
                back = actions.contains(&BarAction::Back);
                refresh = actions.contains(&BarAction::Refresh);
            });
        if back {
            self.view = View::Picker;
        }
        match self.view {
            View::Picker => {
                if let Some(broker) = picker::page(ui, &snapshot, self.id) {
                    self.view = View::Page(broker);
                }
            }
            View::Page(broker) => {
                open_settings = self.ibkr.page(ui, &snapshot, host, broker, &self.quotes);
            }
        }
        if refresh {
            host.refresh(Notify::from(&ctx));
            ui.ctx().request_repaint();
        }
        if open_settings {
            return Some(BrokerTabAction::OpenSettings);
        }
        // Coming back to the tab or to its window asks IBKR again, at most once every five minutes,
        // measured from the last attempt. The tab's own frames never ask.
        let due = activated && host.snapshot().auto_refresh_due(crate::clock::now_ms());
        due.then_some(BrokerTabAction::Refresh)
    }

    /// Notes that the tab is drawn at `frame` with the window focused or not. True when this is the
    /// first frame of a showing, or the first after the window regained the focus: the moments the
    /// tab may ask IBKR for a statement again.
    fn note_shown(&mut self, frame: u64, focused: bool) -> bool {
        let became_active = self.last_frame.is_none_or(|last| frame > last + 1);
        let gained_focus = focused && !self.was_focused;
        self.last_frame = Some(frame);
        self.was_focused = focused;
        became_active || gained_focus
    }
}

/// The view the tab opens on. One broker the app can read is not a choice, so its page opens
/// directly once it is set up; the picker is for a broker not set up yet, and for a second broker a
/// later version offers. `broker_count` is [`Broker::ALL`]'s length.
fn initial_view(snapshot: &IbkrSnapshot) -> View {
    if opens_directly(Broker::ALL.len(), snapshot.is_connected()) {
        View::Page(Broker::ALL[0])
    } else {
        View::Picker
    }
}

/// Whether the tab opens a broker's page without a picker click: exactly one broker is offered and
/// it is set up. A second broker makes the picker the way in again.
fn opens_directly(broker_count: usize, set_up: bool) -> bool {
    broker_count == 1 && set_up
}

/// The bar's items: back to the picker on the left once there is more than one broker to choose
/// from, and Refresh, which asks the broker for the statement again, at the right.
fn bar_items(view: View, snapshot: &IbkrSnapshot) -> (Vec<BarItem>, Vec<BarItem>) {
    let View::Page(broker) = view else {
        return (Vec::new(), Vec::new());
    };
    let left = if Broker::ALL.len() > 1 {
        vec![BarItem::Button(
            BarButton::new("broker-back", tr!("Back to the brokers"))
                .icon(Icon::ChevronLeft)
                .label(tr!("Brokers"))
                .on_click(BarAction::Back),
        )]
    } else {
        Vec::new()
    };
    (
        left,
        vec![BarItem::Button(
            BarButton::new("broker-refresh", refresh_tip(broker, snapshot))
                .icon(Icon::Repeat)
                .label(tr!("Refresh"))
                .busy(snapshot.reading)
                .enabled(snapshot.is_connected() && !snapshot.reading)
                .on_click(BarAction::Refresh),
        )],
    )
}

/// What the Refresh button says it will do, in the words of the broker it would ask: each broker
/// names its own statement and the settings it is read with.
fn refresh_tip(broker: Broker, snapshot: &IbkrSnapshot) -> String {
    match broker {
        Broker::InteractiveBrokers => ibkr::refresh_tip(snapshot),
    }
}

/// Runs `content` in the page's centred column, inset from the window's edges.
pub(crate) fn centred<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    centred_at(ui, CONTENT_MAX_WIDTH, content)
}

/// Runs `content` in a centred column no wider than `max_width`.
pub(crate) fn centred_at<R>(ui: &mut Ui, max_width: f32, content: impl FnOnce(&mut Ui) -> R) -> R {
    let full = ui.max_rect();
    let width = full.width().min(max_width) - 2.0 * PAGE_MARGIN;
    let left = full.center().x - width / 2.0;
    let column = egui::Rect::from_min_max(
        egui::pos2(left, full.top()),
        egui::pos2(left + width, full.bottom()),
    );
    ui.scope_builder(UiBuilder::new().max_rect(column), content)
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::keychain::api_keys::MemoryBackend;
    use crate::service::keychain::flex_token::FlexTokenStore;
    use crate::store::Store;
    use crate::ui::render_tests::{Clicker, Screen};
    use degenview_broker_core::{
        AssetCategory, Nav, OptionRight, ParsedPositions, Position, SoldOption, Trade, TradeSide,
        YearToDate,
    };
    use eframe::egui::vec2;
    use std::sync::{Arc, Mutex};

    /// A host with nothing read yet, on a memory store and a memory secret store: the page as it is
    /// drawn the first time. `set_up` saves a Flex token and a query id, the two halves of a broker
    /// the app can read.
    fn host_with(report: Option<ParsedPositions>, set_up: bool) -> IbkrHost {
        let store = Arc::new(Mutex::new(
            Store::open_in_memory().expect("in-memory store"),
        ));
        let tokens: &'static FlexTokenStore = Box::leak(Box::new(FlexTokenStore::with_backend(
            Box::new(MemoryBackend::default()),
        )));
        if set_up {
            tokens.save("TOKEN123").expect("a saved token");
        }
        let mut host = IbkrHost::new(store, tokens, crate::host::ibkr::no_rates());
        if set_up {
            host.set_query_id("123456");
        }
        if let Some(report) = report {
            host.plant_statement(report);
            // What the app's own rates made of the account's value: a test's host is given no rate
            // service, so the dollars are planted as the worker would have worked them out.
            host.plant_nav_usd(usd());
        }
        host.without_chains()
    }

    fn host(report: Option<ParsedPositions>) -> IbkrHost {
        host_with(report, false)
    }

    /// A long option the account bought, as its Open Positions row keeps it: the contract in its
    /// symbol, what it cost and the statement's last price for it.
    fn bought_option(
        symbol: &str,
        description: &str,
        quantity: f64,
        cost: f64,
        mark: f64,
        currency: &str,
    ) -> Position {
        Position {
            account: "U1234567".to_owned(),
            conid: None,
            symbol: symbol.to_owned(),
            description: description.to_owned(),
            category: AssetCategory::Other("OPT".to_owned()),
            listing_exchange: "NASDAQ".to_owned(),
            currency: currency.to_owned(),
            fx_rate_to_base: None,
            quantity,
            cost_basis_price: cost,
            cost_basis_money: Some(cost * quantity),
            mark_price: Some(mark),
            position_value: Some(mark * quantity),
            report_date: None,
        }
    }

    /// A statement of one holding, one fill of it, one contract sold and one row no chart takes.
    fn report() -> ParsedPositions {
        use degenview_broker_core::{SkipReason, Skipped};
        ParsedPositions {
            positions: vec![Position {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "NU".to_owned(),
                description: "Nu Holdings Ltd - Class A".to_owned(),
                category: AssetCategory::Stock,
                listing_exchange: "NYSE".to_owned(),
                currency: "USD".to_owned(),
                fx_rate_to_base: None,
                quantity: 300.0,
                cost_basis_price: 12.003_333_3,
                cost_basis_money: Some(3_601.0),
                mark_price: Some(13.47),
                position_value: Some(4_041.0),
                report_date: None,
            }],
            trades: vec![Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "NU".to_owned(),
                category: AssetCategory::Stock,
                currency: "USD".to_owned(),
                side: TradeSide::Buy,
                quantity: 300.0,
                price: 12.01,
                at_ms: 1_770_126_000_000,
            }],
            option_fills: vec![Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "NU    270115C00015000".to_owned(),
                category: AssetCategory::Other("OPT".to_owned()),
                currency: "USD".to_owned(),
                side: TradeSide::Sell,
                quantity: 3.0,
                price: 6.5,
                at_ms: 1_770_212_400_000,
            }],
            options: vec![
                SoldOption {
                    underlying: "NU".to_owned(),
                    symbol: "NU    270115C00018000".to_owned(),
                    conid: None,
                    right: OptionRight::Call,
                    strike: 18.0,
                    expiry_ms: degenview_market_core::market::session::local_instant(
                        degenview_market_core::calendar::days_from_civil(2027, 1, 15),
                        degenview_market_core::market::session::OPEN_MS,
                    ),
                    contracts: 3.0,
                    premium: 6.5,
                    currency: "USD".to_owned(),
                    fx_rate_to_base: None,
                    mark_price: None,
                    sold_at_ms: Some(1_770_212_400_000),
                    closed_at_ms: None,
                    bought_back: None,
                },
                SoldOption {
                    underlying: "SOFI".to_owned(),
                    symbol: "SOFI  270115P00016000".to_owned(),
                    conid: None,
                    right: OptionRight::Put,
                    strike: 16.0,
                    expiry_ms: degenview_market_core::market::session::local_instant(
                        degenview_market_core::calendar::days_from_civil(2027, 1, 15),
                        degenview_market_core::market::session::OPEN_MS,
                    ),
                    contracts: 1.0,
                    premium: 1.2,
                    currency: "USD".to_owned(),
                    fx_rate_to_base: Some(0.85),
                    mark_price: None,
                    sold_at_ms: None,
                    closed_at_ms: None,
                    bought_back: None,
                },
                SoldOption {
                    underlying: "ORCL".to_owned(),
                    symbol: "ORCL  270219P00200000".to_owned(),
                    conid: None,
                    right: OptionRight::Put,
                    strike: 200.0,
                    expiry_ms: degenview_market_core::market::session::local_instant(
                        degenview_market_core::calendar::days_from_civil(2027, 2, 19),
                        degenview_market_core::market::session::OPEN_MS,
                    ),
                    contracts: 1.0,
                    premium: 4.0,
                    currency: "USD".to_owned(),
                    fx_rate_to_base: Some(0.85),
                    mark_price: None,
                    sold_at_ms: None,
                    closed_at_ms: None,
                    bought_back: None,
                },
            ],
            long_options: vec![bought_option(
                "GRAB  271217C00004500",
                "GRAB 17DEC27 4.5 C",
                1.0,
                2.35,
                2.7,
                "USD",
            )],
            bond_fills: vec![Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "US912828XG87".to_owned(),
                category: AssetCategory::Other("BOND".to_owned()),
                currency: "USD".to_owned(),
                side: TradeSide::Buy,
                quantity: 10_000.0,
                price: 98.5156,
                at_ms: 1_770_300_000_000,
            }],
            skipped: vec![Skipped {
                symbol: "AAPL  260116C00200000".to_owned(),
                category: AssetCategory::Other("OPT".to_owned()),
                reason: SkipReason::NotAChartable,
            }],
            unreadable: 1,
            sections: vec![
                "Equity Summary in Base".to_owned(),
                "Open Positions".to_owned(),
                "Trades".to_owned(),
            ],
            nav: Some(nav()),
            ..ParsedPositions::default()
        }
    }

    /// The account's value, in the account's own currency and its parts: what the page states above
    /// the positions.
    fn nav() -> Nav {
        Nav {
            account: "U1234567".to_owned(),
            currency: "EUR".to_owned(),
            total: 86_127.711_446_018,
            cash: Some(24_915.034_089_418),
            stocks: Some(48_205.189_404_4),
            options: Some(-5_095.915_636_7),
            bonds: Some(0.0),
            report_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z"),
        }
    }

    /// What the app's own rate service made of that figure, as the worker would have worked it out.
    fn usd() -> crate::host::ibkr::NavInUsd {
        crate::host::ibkr::NavInUsd {
            total: 93_327.986_556,
            rate: 1.0836,
            rate_ms: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                .expect("a day"),
        }
    }

    /// The tab opens on the brokers, and a click on one shows its page: the tab is a way into a
    /// broker, not a page about one.
    #[test]
    fn the_tab_opens_on_the_brokers_and_a_click_shows_the_one_picked() {
        let mut host = host(Some(report()));
        let mut tab = BrokerTab::new(1);
        // Tall enough for the whole page, so every table it carries is drawn rather than scrolled
        // out of the window.
        let mut screen = Clicker::new(vec2(1100.0, 1600.0));
        let mut body = |ui: &mut Ui| {
            let _ = tab.ui(ui, &mut host);
        };
        // Two frames: the first lays the page out, the second draws it where it sits.
        screen.frame(Vec::new(), &mut body);
        screen.frame(Vec::new(), &mut body);
        assert!(
            screen
                .words()
                .iter()
                .any(|word| word.as_str() == "Interactive Brokers"),
            "{:?}",
            screen.words()
        );
        assert!(
            !screen
                .words()
                .iter()
                .any(|word| word.as_str() == tr!("Current positions")),
            "the page is behind the picker: {:?}",
            screen.words()
        );
        screen.click_text("Interactive Brokers", &mut body);
        let words = screen.words();
        for expected in [
            tr!("Account"),
            tr!("Shares"),
            tr!("Options"),
            tr!("Account value"),
            tr!("Recent activity"),
        ] {
            assert!(
                words.iter().any(|text| *text == expected),
                "{expected} is not on the cockpit: {words:?}"
            );
        }
        for gone in [
            tr!("Cards"),
            tr!("Tables"),
            tr!("Views"),
            tr!("Needs attention"),
            tr!("Current positions"),
            tr!("Past trades"),
        ] {
            assert!(
                !words.iter().any(|text| *text == gone),
                "{gone} is still on the cockpit: {words:?}"
            );
        }
        // The options have a tab of their own, with the contract card on it.
        screen.click_text(tr!("Options"), &mut body);
        let words = screen.words();
        for expected in ["3 × Short $18 call"] {
            assert!(
                words.iter().any(|text| *text == expected),
                "{expected} is not on the options tab: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word == tr!("Account value")),
            "one tab shows one part at a time: {words:?}"
        );
    }

    /// One broker that is set up is not a choice: its page opens without a picker click, and there
    /// is no back button because there is nowhere else to go.
    #[test]
    fn one_set_up_broker_opens_its_page_directly() {
        let mut host = host_with(Some(report()), true);
        let mut tab = BrokerTab::new(1);
        let mut screen = Screen::new(vec2(1100.0, 1300.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word == tr!("Account value")),
            "{words:?}"
        );
        assert!(words.iter().any(|word| word == tr!("Shares")), "{words:?}");
        assert!(
            !words.iter().any(|word| word == "Choose"),
            "the picker is behind the page: {words:?}"
        );
        assert!(
            !words.iter().any(|word| word == tr!("Back to the brokers")),
            "one broker has nowhere to go back to: {words:?}"
        );
    }

    /// A broker that is not set up has nothing to open, so the picker says so.
    #[test]
    fn one_unconfigured_broker_shows_the_picker() {
        let mut host = host(None);
        let mut tab = BrokerTab::new(1);
        let mut screen = Screen::new(vec2(900.0, 600.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        assert!(
            words.iter().any(|word| word == "Interactive Brokers"),
            "{words:?}"
        );
        assert!(
            words
                .iter()
                .any(|word| word == "Flex statement · not set up yet"),
            "{words:?}"
        );
    }

    /// A second broker makes the tab a choice again, so the picker is the way in even when one of
    /// them is set up.
    #[test]
    fn a_second_broker_shows_the_picker() {
        assert!(opens_directly(1, true));
        assert!(!opens_directly(1, false));
        assert!(!opens_directly(2, true));
    }

    /// The tab knows a first showing and a regained window focus from the next frame of the same
    /// showing, and from a frame gap that means it was hidden and shown again.
    #[test]
    fn the_tab_notes_its_first_showing_and_a_regained_focus_not_every_frame() {
        let mut tab = BrokerTab::new(1);
        assert!(tab.note_shown(10, false), "the first showing");
        assert!(!tab.note_shown(11, false), "the next frame is not new");
        assert!(tab.note_shown(20, false), "a gap means it was shown again");
        assert!(!tab.note_shown(21, false));
        assert!(tab.note_shown(22, true), "the window regained the focus");
        assert!(
            !tab.note_shown(23, true),
            "still focused, still the same showing"
        );
        assert!(!tab.note_shown(24, false), "losing the focus asks nothing");
        assert!(tab.note_shown(25, true), "regaining it asks again");
    }

    /// Opening the tab asks the app to read the statement again, while the next frame of the same
    /// showing asks nothing: the five-minute floor and the showing decide, never the frame count.
    #[test]
    fn the_tab_asks_for_a_refresh_when_it_opens_and_not_on_the_next_frame() {
        let mut host = host_with(Some(report()), true);
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        let mut screen = Screen::new(vec2(1100.0, 900.0));
        let mut first = None;
        screen.run(Vec::new(), |ui| {
            first = tab.ui(ui, &mut host);
        });
        assert_eq!(first, Some(BrokerTabAction::Refresh));
        let mut second = None;
        screen.run(Vec::new(), |ui| {
            second = tab.ui(ui, &mut host);
        });
        assert_eq!(second, None, "the next frame does not ask again");
    }

    /// A query that asks for the fills but not the positions says which section is missing, rather
    /// than reading as an account that holds nothing.
    #[test]
    fn a_statement_without_positions_names_the_section_to_ask_for() {
        let mut host = host(Some(ParsedPositions {
            sections: vec!["Trades".to_owned()],
            trades: Vec::new(),
            ..ParsedPositions::default()
        }));
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        let mut screen = Screen::new(vec2(1100.0, 900.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        assert!(
            words
                .iter()
                .any(|word| *word == tr!("The statement has no Open Positions section")),
            "{words:?}"
        );
    }

    /// A statement that lists contracts but no shares still draws the contracts: the card is the
    /// option and its leg, not a page saying there is nothing.
    #[test]
    fn a_statement_of_options_alone_draws_its_card() {
        let mut host = host(Some(ParsedPositions {
            options: vec![SoldOption {
                underlying: "NU".to_owned(),
                symbol: "NU    270115C00018000".to_owned(),
                conid: None,
                right: OptionRight::Call,
                strike: 18.0,
                expiry_ms: degenview_market_core::market::session::local_instant(
                    degenview_market_core::calendar::days_from_civil(2027, 1, 15),
                    degenview_market_core::market::session::OPEN_MS,
                ),
                contracts: 1.0,
                premium: 6.5,
                currency: "USD".to_owned(),
                fx_rate_to_base: None,
                mark_price: None,
                sold_at_ms: None,
                closed_at_ms: None,
                bought_back: None,
            }],
            sections: vec!["Open Positions".to_owned()],
            ..ParsedPositions::default()
        }));
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        tab.ibkr.select(ibkr::Tab::Options);
        let mut screen = Screen::new(vec2(1100.0, 900.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        for expected in [tr!("Options"), "1 × Short $18 call", tr!("Sold options")] {
            assert!(
                words.iter().any(|word| *word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
    }

    /// On a wide window the cards spread three across rather than two.
    #[test]
    fn a_wide_page_draws_three_option_cards_across() {
        let mut host = host(Some(cockpit_report()));
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        tab.ibkr.select(ibkr::Tab::Options);
        let mut screen = Screen::new(vec2(1700.0, 1400.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let cards: Vec<_> = [
            "3 × Short $18 call",
            "1 × Short €16 put",
            "1 × Short $200 put",
            "1 × Short $10 call",
        ]
        .into_iter()
        .map(|title| (title, Screen::position_of(&output, title).expect(title)))
        .collect();
        let top = cards
            .iter()
            .map(|(_, at)| at.y)
            .fold(f32::INFINITY, f32::min);
        let mut row: Vec<_> = cards
            .iter()
            .filter(|(_, at)| (at.y - top).abs() < 8.0)
            .collect();
        assert_eq!(row.len(), 3, "three cards share the top row: {cards:?}");
        row.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
        for pair in row.windows(2) {
            assert!(pair[0].1.x < pair[1].1.x, "the cards read across: {pair:?}");
        }
    }

    /// The page is drawn in the pseudo-locale, on every tab, without a cut label and without a
    /// literal that slipped past `tr!`.
    #[test]
    fn the_cockpit_is_drawn_in_the_pseudo_locale() {
        use crate::i18n::{Locale, with_locale};
        let mut host = host(Some(cockpit_report()));
        let mut screen = Screen::new(vec2(1100.0, 1900.0));
        for section in [ibkr::Tab::Account, ibkr::Tab::Shares, ibkr::Tab::Options] {
            let mut tab = BrokerTab::new(1);
            tab.view = View::Page(Broker::InteractiveBrokers);
            tab.ibkr.select(section);
            let drawn = with_locale(Locale::PSEUDO, || {
                screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                });
                screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                })
            });
            assert!(
                Screen::truncated_text(&drawn).is_empty(),
                "{section:?}: {:?}",
                Screen::truncated_text(&drawn)
            );
            let words = Screen::words(&drawn);
            let untranslated = Screen::untranslated(
                &words,
                &[
                    "Interactive Brokers",
                    "NU",
                    "SOFI",
                    "PATH",
                    "GRAB",
                    "U1234567",
                    "Nu Holdings Ltd - Class A",
                    "SOFI Inc",
                    "PATH Inc",
                    "NU Inc",
                ],
            );
            assert!(untranslated.is_empty(), "{section:?}: {untranslated:?}");
        }
    }

    /// The cockpit with something to raise, an expiry and a closed contract.
    fn cockpit_report() -> ParsedPositions {
        use degenview_broker_core::{SkipReason, Skipped};
        let day = |year: i64, month: i64, day: i64| {
            degenview_market_core::market::session::local_instant(
                degenview_market_core::calendar::days_from_civil(year, month, day),
                degenview_market_core::market::session::OPEN_MS,
            )
        };
        let stock = |symbol: &str, quantity: f64, mark: Option<f64>| Position {
            account: "U1234567".to_owned(),
            conid: None,
            symbol: symbol.to_owned(),
            description: format!("{symbol} Inc"),
            category: AssetCategory::Stock,
            listing_exchange: "NASDAQ".to_owned(),
            currency: "EUR".to_owned(),
            fx_rate_to_base: None,
            quantity,
            cost_basis_price: mark.unwrap_or(12.0) * 0.8,
            cost_basis_money: Some(mark.unwrap_or(12.0) * 0.8 * quantity),
            mark_price: mark,
            position_value: mark.map(|mark| mark * quantity),
            report_date: None,
        };
        let sold = |underlying: &str,
                    right: OptionRight,
                    strike: f64,
                    contracts: f64,
                    premium: f64,
                    expiry: i64,
                    currency: &str| SoldOption {
            underlying: underlying.to_owned(),
            symbol: format!(
                "{underlying:<6}270115{}{:08.0}",
                right.letter(),
                strike * 1000.0
            ),
            conid: None,
            right,
            strike,
            expiry_ms: expiry,
            contracts,
            premium,
            currency: currency.to_owned(),
            fx_rate_to_base: None,
            mark_price: None,
            sold_at_ms: Some(day(2026, 1, 5)),
            closed_at_ms: None,
            bought_back: None,
        };
        let mut orcl = sold(
            "ORCL",
            OptionRight::Put,
            200.0,
            1.0,
            4.0,
            day(2027, 2, 19),
            "USD",
        );
        orcl.fx_rate_to_base = Some(0.85);
        ParsedPositions {
            positions: vec![
                stock("NU", 300.0, Some(19.0)),
                stock("SOFI", 100.0, Some(15.28)),
                stock("PATH", 250.0, None),
            ],
            options: vec![
                sold(
                    "NU",
                    OptionRight::Call,
                    18.0,
                    3.0,
                    6.5,
                    day(2026, 12, 10),
                    "USD",
                ),
                sold(
                    "SOFI",
                    OptionRight::Put,
                    16.0,
                    1.0,
                    1.2,
                    day(2026, 12, 24),
                    "EUR",
                ),
                orcl,
                // A sold call far out of the money whose premium the chain has mostly left: the
                // gallery's Close example.
                sold(
                    "GRAB",
                    OptionRight::Call,
                    10.0,
                    1.0,
                    0.30,
                    day(2027, 1, 15),
                    "USD",
                ),
            ],
            long_options: vec![
                bought_option(
                    "GRAB  271217C00004500",
                    "GRAB 17DEC27 4.5 C",
                    1.0,
                    2.35,
                    2.7,
                    "USD",
                ),
                bought_option(
                    "GRAB  271217C00007000",
                    "GRAB 17DEC27 7 C",
                    2.0,
                    1.10,
                    1.45,
                    "USD",
                ),
            ],
            trades: vec![Trade {
                account: "U1234567".to_owned(),
                conid: None,
                symbol: "PATH".to_owned(),
                category: AssetCategory::Stock,
                currency: "EUR".to_owned(),
                side: TradeSide::Buy,
                quantity: 250.0,
                price: 14.72,
                at_ms: 1_770_126_000_000,
            }],
            option_fills: vec![
                Trade {
                    account: "U1234567".to_owned(),
                    conid: None,
                    symbol: "SOFI  270115C00015000".to_owned(),
                    category: AssetCategory::Other("OPT".to_owned()),
                    currency: "EUR".to_owned(),
                    side: TradeSide::Sell,
                    quantity: 2.0,
                    price: 6.5,
                    at_ms: 1_770_126_000_000,
                },
                Trade {
                    account: "U1234567".to_owned(),
                    conid: None,
                    symbol: "SOFI  270115C00015000".to_owned(),
                    category: AssetCategory::Other("OPT".to_owned()),
                    currency: "EUR".to_owned(),
                    side: TradeSide::Buy,
                    quantity: 2.0,
                    price: 2.5,
                    at_ms: 1_770_212_400_000,
                },
            ],
            skipped: vec![Skipped {
                symbol: "AAPL  260116C00200000".to_owned(),
                category: AssetCategory::Other("OPT".to_owned()),
                reason: SkipReason::NotAChartable,
            }],
            sections: vec![
                "Equity Summary in Base".to_owned(),
                "Open Positions".to_owned(),
                "Trades".to_owned(),
            ],
            nav: Some(Nav {
                account: "U1234567".to_owned(),
                currency: "EUR".to_owned(),
                total: 100_000.0,
                cash: Some(40_000.0),
                stocks: Some(62_000.0),
                options: Some(-2_000.0),
                bonds: Some(0.0),
                report_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z"),
            }),
            year_to_date: Some(YearToDate {
                account: "U1234567".to_owned(),
                currency: "EUR".to_owned(),
                from_total: 88_000.0,
                from_date: degenview_market_core::calendar::parse_iso8601("2026-01-02T00:00:00Z")
                    .expect("a day"),
                to_total: 100_000.0,
                to_date: degenview_market_core::calendar::parse_iso8601("2026-12-02T00:00:00Z")
                    .expect("a day"),
            }),
            ..ParsedPositions::default()
        }
    }

    /// The cockpit as a person sees it, with a card, an expiry, attention and a closed contract:
    /// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib broker_cockpit_gallery -- --ignored`.
    /// The quote book the pictures show: ORCL at $150, which is in the money for the 200 put, NU at
    /// $20.50, which leads the statement's $19 for the 18 call, and GRAB at $5, which prices the
    /// bought 4.5 and 7 calls the statement does not. SOFI stays on the statement's own mark.
    fn gallery_quotes() -> BrokerQuotes {
        let book = WatchlistQuoteBook::default();
        use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
        use degenview_market_core::{DataSource, InstrumentId};
        let live = |last: f64| WatchlistQuote {
            last: Some(last),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        };
        book.apply(std::collections::HashMap::from([
            (
                InstrumentId::new(DataSource::Yahoo, "ORCL").key(),
                live(150.0),
            ),
            (InstrumentId::new(DataSource::Yahoo, "NU").key(), live(20.5)),
            (
                InstrumentId::new(DataSource::Yahoo, "SOFI").key(),
                live(15.5),
            ),
            (
                InstrumentId::new(DataSource::Yahoo, "PATH").key(),
                live(10.5),
            ),
            (
                InstrumentId::new(DataSource::Yahoo, "GRAB").key(),
                live(5.0),
            ),
        ]));
        BrokerQuotes::from_book(book)
    }

    #[test]
    #[ignore = "writes images for a person to look at: DEGENVIEW_GALLERY_DIR=… cargo test --lib broker_cockpit_gallery -- --ignored"]
    fn broker_cockpit_gallery() {
        use crate::ui::render_tests::gallery_dir;
        use crate::ui::theme::{AppTheme, apply};
        let mut host = host(Some(cockpit_report()));
        host.plant_implied_vols([
            ("NU270115C00018000".to_owned(), 0.42),
            ("SOFI270115P00016000".to_owned(), 0.55),
            ("ORCL270115P00200000".to_owned(), 0.31),
            ("GRAB270115C00010000".to_owned(), 0.45),
            ("GRAB271217C00004500".to_owned(), 0.45),
            ("GRAB271217C00007000".to_owned(), 0.47),
        ]);
        host.plant_option_prices([
            // NU and SOFI have more than 80% of their premium left, so their deltas roll them;
            // GRAB's sold call has kept only 20%, so it closes.
            ("NU270115C00018000".to_owned(), 8.0),
            ("SOFI270115P00016000".to_owned(), 0.9),
            ("ORCL270115P00200000".to_owned(), 3.0),
            ("GRAB270115C00010000".to_owned(), 0.06),
            ("GRAB271217C00004500".to_owned(), 2.70),
            ("GRAB271217C00007000".to_owned(), 1.45),
        ]);
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for (tab_name, section) in [
                ("account", ibkr::Tab::Account),
                ("shares", ibkr::Tab::Shares),
                ("options", ibkr::Tab::Options),
            ] {
                let mut screen = Screen::new(vec2(1200.0, 1900.0));
                apply(&screen.ctx, app_theme);
                let mut tab = BrokerTab::new(1);
                tab.view = View::Page(Broker::InteractiveBrokers);
                tab.ibkr.select(section);
                tab.set_quotes(gallery_quotes());
                screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                });
                let page = screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                });
                if gallery_dir().is_some() {
                    screen.save(&format!("broker-cockpit-{name}-{tab_name}"), page);
                }
            }
        }
        // The two card tabs at a narrow window: one column each, and the greeks wrap.
        for (tab_name, section) in [
            ("shares", ibkr::Tab::Shares),
            ("options", ibkr::Tab::Options),
        ] {
            let mut screen = Screen::new(vec2(600.0, 1400.0));
            apply(&screen.ctx, AppTheme::Dark);
            let mut tab = BrokerTab::new(1);
            tab.view = View::Page(Broker::InteractiveBrokers);
            tab.ibkr.select(section);
            tab.set_quotes(gallery_quotes());
            screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            let page = screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            if gallery_dir().is_some() {
                screen.save(&format!("broker-cockpit-narrow-{tab_name}"), page);
            }
        }
        // The card tab at a wide window: three cards across.
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let mut screen = Screen::new(vec2(1700.0, 1900.0));
            apply(&screen.ctx, app_theme);
            let mut tab = BrokerTab::new(1);
            tab.view = View::Page(Broker::InteractiveBrokers);
            tab.ibkr.select(ibkr::Tab::Options);
            tab.set_quotes(gallery_quotes());
            screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            let page = screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            if gallery_dir().is_some() {
                screen.save(&format!("broker-cockpit-wide-{name}-options"), page);
            }
        }
    }

    /// A statement that is not set up points at the Settings page where the query id and token are
    /// entered, and says so with a button.
    #[test]
    fn the_unconfigured_page_offers_the_settings_page() {
        let mut host = host(None);
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        let mut screen = Clicker::new(vec2(900.0, 700.0));
        let mut clicked = None;
        {
            let mut body = |ui: &mut Ui| {
                if let Some(action) = tab.ui(ui, &mut host) {
                    clicked = Some(action);
                }
            };
            screen.frame(Vec::new(), &mut body);
            screen.frame(Vec::new(), &mut body);
            assert!(
                screen
                    .words()
                    .iter()
                    .any(|word| word.as_str() == tr!("Open Settings")),
                "{:?}",
                screen.words()
            );
            screen.click_text(tr!("Open Settings"), &mut body);
        }
        assert_eq!(clicked, Some(BrokerTabAction::OpenSettings));
    }

    /// The page hands the option cards the app's own rate: a USD put in the EUR account shows its
    /// own need in dollars and the sold puts' summary in euros, converted into the cash's currency.
    #[test]
    fn a_usd_put_in_the_eur_account_uses_the_apps_rate() {
        let mut report = report();
        let mut option = report.options.remove(0);
        option.right = OptionRight::Put;
        option.strike = 20.0;
        option.contracts = 2.0;
        option.currency = "USD".to_owned();
        option.symbol = "NU    270115P00020000".to_owned();
        report.options = vec![option];
        let mut host = host(Some(report));
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        tab.ibkr.select(ibkr::Tab::Options);
        // Tall enough for the card's assignment line, below the header's last price.
        let mut screen = Screen::new(vec2(1100.0, 1600.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        for expected in [
            "$4,000.00",
            "Assignment cash €3,691.40 of €24,915.03 cash · 15%",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
        assert!(
            !words.iter().any(|word| word.contains("converted")),
            "the cards no longer name a conversion: {words:?}"
        );
    }

    /// The page's option cards read the greeks the statement's chains published, and say a
    /// contract without a volatility has none.
    #[test]
    fn the_page_shows_the_option_greeks_from_the_chain() {
        let mut host = host(Some(report()));
        host.plant_implied_vols([("NU270115C00018000".to_owned(), 0.42)]);
        host.plant_chain_underlyings([("NU".to_owned(), 14.5)]);
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        tab.ibkr.select(ibkr::Tab::Options);
        let mut screen = Screen::new(vec2(1100.0, 1600.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        for expected in ["Delta", "Gamma", "Theta (per day)", "Vega (per 1% vol)"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
        assert!(
            !words
                .iter()
                .any(|word| word.contains("No implied volatility")),
            "the contract has a volatility: {words:?}"
        );
    }

    /// The page draws the playbook suggestion its chain price gives.
    #[test]
    fn the_page_shows_the_playbook_suggestion() {
        let mut host = host(Some(report()));
        host.plant_option_prices([("NU270115C00018000".to_owned(), 1.3)]);
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        tab.ibkr.select(ibkr::Tab::Options);
        let mut screen = Screen::new(vec2(1100.0, 1600.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        for expected in ["Close", "80.0% of the premium captured", "1 to close"] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
    }

    /// The account's value is on the page above the positions: the statement's own figure, and the
    /// dollars the app's rate service made of it, marked as an estimate.
    #[test]
    fn the_page_states_what_the_account_was_worth() {
        let mut host = host(Some(report()));
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        let mut screen = Screen::new(vec2(1100.0, 800.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        for expected in [
            "Account value",
            "€86,127.71",
            "≈ $93,327.99 · USD estimate at the Dec 2, 2026 ECB rate",
        ] {
            assert!(
                words.iter().any(|word| word == expected),
                "{expected} is not on the page: {words:?}"
            );
        }
    }

    /// The raw query panel sits under the account and its activity, where it can fold away.
    #[test]
    fn the_query_panel_sits_below_the_account_and_its_activity() {
        let mut host = host(Some(report()));
        host.plant_report(degenview_broker_core::Report {
            sections: vec![degenview_broker_core::Section {
                name: "Open Positions".to_owned(),
                columns: vec!["Symbol".to_owned()],
                rows: vec![vec![degenview_broker_core::Cell::Text("NU".to_owned())]],
            }],
        });
        let mut tab = BrokerTab::new(1);
        tab.view = View::Page(Broker::InteractiveBrokers);
        let mut screen = Screen::new(vec2(1100.0, 900.0));
        screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let output = screen.run(Vec::new(), |ui| {
            let _ = tab.ui(ui, &mut host);
        });
        let words = Screen::words(&output);
        let activity = words
            .iter()
            .position(|word| word == "Recent activity")
            .expect("the activity section");
        let query = words
            .iter()
            .position(|word| word == "What this query carries")
            .expect("the query panel");
        assert!(
            activity < query,
            "the query panel is at the foot of the account tab: {words:?}"
        );
    }

    /// The picker in the pseudo-locale, 40% longer than English: nothing is cut, and no literal
    /// slipped past `tr!`.
    #[test]
    fn the_picker_is_drawn_in_the_pseudo_locale() {
        use crate::i18n::{Locale, with_locale};
        let mut host = host(Some(report()));
        let mut tab = BrokerTab::new(1);
        let mut screen = Screen::new(vec2(900.0, 600.0));
        let output = with_locale(Locale::PSEUDO, || {
            screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            })
        });
        let words = Screen::words(&output);
        assert!(
            Screen::truncated_text(&output).is_empty(),
            "{:?}",
            Screen::truncated_text(&output)
        );
        let untranslated = Screen::untranslated(&words, &["Interactive Brokers"]);
        assert!(untranslated.is_empty(), "{untranslated:?}");
    }

    /// The tab as a person sees it: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib
    /// broker_page_gallery -- --ignored`.
    #[test]
    #[ignore = "writes images for a person to look at: DEGENVIEW_GALLERY_DIR=… cargo test --lib broker_page_gallery -- --ignored"]
    fn broker_page_gallery() {
        use crate::ui::render_tests::gallery_dir;
        use crate::ui::theme::{AppTheme, apply};
        let mut empty_host = host(None);
        let mut host = host(Some(report()));
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            // Tall enough for every table the page carries: the picture is of the whole page.
            let mut screen = Screen::new(vec2(1200.0, 1400.0));
            apply(&screen.ctx, app_theme);
            // The picker and the page it opens onto. The first frame lays each one out, the second
            // draws it where it sits.
            let mut tab = BrokerTab::new(1);
            tab.set_quotes(gallery_quotes());
            screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            let picked = screen.run(Vec::new(), |ui| {
                let _ = tab.ui(ui, &mut host);
            });
            if gallery_dir().is_some() {
                screen.save(&format!("broker-picker-{name}"), picked);
            }
            tab.view = View::Page(Broker::InteractiveBrokers);
            for (tab_name, section) in [
                ("account", ibkr::Tab::Account),
                ("shares", ibkr::Tab::Shares),
                ("options", ibkr::Tab::Options),
            ] {
                tab.ibkr.select(section);
                screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                });
                let page = screen.run(Vec::new(), |ui| {
                    let _ = tab.ui(ui, &mut host);
                });
                if gallery_dir().is_some() {
                    screen.save(&format!("broker-page-{name}-{tab_name}"), page);
                }
            }
            // The page before the Flex query id and token are set: the empty state and its way
            // into Settings.
            let mut empty_tab = BrokerTab::new(2);
            empty_tab.view = View::Page(Broker::InteractiveBrokers);
            screen.run(Vec::new(), |ui| {
                let _ = empty_tab.ui(ui, &mut empty_host);
            });
            let empty = screen.run(Vec::new(), |ui| {
                let _ = empty_tab.ui(ui, &mut empty_host);
            });
            if gallery_dir().is_some() {
                screen.save(&format!("broker-page-empty-{name}"), empty);
            }
        }
    }
}
