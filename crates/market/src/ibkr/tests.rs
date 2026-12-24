//! Interactive Brokers' venue against a fake program: the questions it asks and how it reads
//! the answers.

use super::Ibkr;
use crate::error::ErrorKind;
use crate::ports::fakes::{GatewayAsked, Rig};
use crate::ports::gateway::{
    Bar, Error, OptionChainData, OptionChainQuote, OptionPrice, Price, Share, Stamp,
};
use crate::venue::candles::{CandleRequest, CandleSource};
use crate::venue::options::{OptionChain, OptionChains, OptionQuote};
use crate::venue::quotes::{QuoteRequest, QuoteSource};
use crate::venue::search::{NAME_SEPARATOR, StockListing, SymbolSearch};
use degenview_market_core::exchange::Market;
use degenview_market_core::market::option;
use degenview_market_core::market::quote::ExtendedSession;
use degenview_market_core::market::session::{self, SessionMode};
use degenview_market_core::{DataSource, Timeframe, VenueSymbol};

const MINUTE: i64 = 60_000;
/// 09:30 New York on Friday 2026-11-13, the session's open.
const OPEN: i64 = 1_794_580_200_000;
/// Friday 2026-11-13 as days since 1970.
const FRIDAY: i64 = 20_770;
const DAY_MS: i64 = 86_400_000;

fn venue(rig: &Rig) -> Ibkr {
    Ibkr::new(&rig.context())
}

fn symbol(text: &str) -> VenueSymbol {
    VenueSymbol::new(DataSource::Ibkr, text)
}

fn bar(stamp: Stamp, price: f64) -> Bar {
    Bar {
        stamp,
        open: price,
        high: price + 1.0,
        low: price - 1.0,
        close: price + 0.5,
        volume: Some(100.0),
    }
}

fn minute_bars(first_ms: i64, step_minutes: i64, count: usize) -> Vec<Bar> {
    (0..count)
        .map(|index| {
            bar(
                Stamp::Instant(first_ms + index as i64 * step_minutes * MINUTE),
                100.0 + index as f64,
            )
        })
        .collect()
}

fn share(ticker: &str, name: &str, exchange: &str, currency: &str, fund: bool) -> Share {
    Share {
        ticker: ticker.to_owned(),
        name: name.to_owned(),
        exchange: exchange.to_owned(),
        currency: currency.to_owned(),
        fund,
    }
}

#[test]
fn the_newest_minute_bars_are_asked_by_the_name_tws_writes_and_come_back_as_candles() {
    let rig = Rig::new();
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 3));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("BRK.B"),
            Timeframe::MINUTE_1,
            3,
        ))
        .unwrap();
    // A share class is a dot in the app and a space to TWS.
    assert_eq!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            ticker: "BRK B".to_owned(),
            length: Timeframe::MINUTE_1,
            session: SessionMode::Regular,
            before_ms: None,
            // The session's grid asks for three times the bars the chart shows.
            count: 9,
        }
    );
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN, OPEN + MINUTE, OPEN + 2 * MINUTE]
    );
    assert_eq!(candles[0].close_time, OPEN + MINUTE - 1);
    assert_eq!(
        (candles[0].open, candles[0].close, candles[0].volume),
        (100.0, 100.5, 100.0)
    );
}

#[test]
fn a_day_is_put_at_the_utc_midnight_of_its_trading_date() {
    let rig = Rig::new();
    rig.gateway.answer_bars(vec![
        bar(Stamp::Day(FRIDAY - 1), 10.0),
        bar(Stamp::Day(FRIDAY), 11.0),
    ]);
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 2))
        .unwrap();
    assert_eq!(candles[1].open_time, FRIDAY * DAY_MS);
    assert_eq!(candles[1].close_time, (FRIDAY + 1) * DAY_MS - 1);
}

#[test]
fn a_length_it_does_not_serve_itself_folds_from_the_half_hours_of_the_session() {
    let rig = Rig::new();
    // Eight half hours from the open are four hours (09:30, 10:30, 11:30, 12:30); the newest two
    // are asked for.
    rig.gateway.answer_bars(minute_bars(OPEN, 30, 8));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("AAPL"),
            Timeframe::HOUR_1,
            2,
        ))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            length: Timeframe::MINUTE_30,
            ..
        }
    ));
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN + 120 * MINUTE, OPEN + 180 * MINUTE]
    );
    // The hour is its two half hours: the first's open, the second's close, the volumes added.
    assert_eq!(candles[0].open, 104.0);
    assert_eq!(candles[0].close, 105.5);
    assert_eq!(candles[0].volume, 200.0);
}

#[test]
fn an_older_page_asks_for_the_bars_before_what_is_held_and_keeps_only_those() {
    let rig = Rig::new();
    // The program answers more than was asked, and some of it not older than the cursor.
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 6));
    let page = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN + 4 * MINUTE,
            3,
        ))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            before_ms: Some(before),
            ..
        } if before == OPEN + 4 * MINUTE
    ));
    // The newest three that open before the cursor.
    assert_eq!(
        page.iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN + MINUTE, OPEN + 2 * MINUTE, OPEN + 3 * MINUTE]
    );
}

#[test]
fn a_short_page_is_the_start_of_the_history_and_no_data_before_it_is_not_a_failure() {
    let rig = Rig::new();
    rig.gateway.answer_bars(minute_bars(OPEN, 1, 2));
    let page = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN + 5 * MINUTE,
            10,
        ))
        .unwrap();
    // Two bars of ten asked for: nothing is asked for again.
    assert_eq!(page.len(), 2);
    assert_eq!(rig.gateway.asked().len(), 1);

    let rig = Rig::new();
    rig.gateway.fail_bars(Error::Refused {
        code: 162,
        message: "Historical Market Data Service error message:HMDS query returned no data"
            .to_owned(),
    });
    let older = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("AAPL"),
            Timeframe::MINUTE_1,
            0,
            OPEN,
            10,
        ))
        .unwrap();
    assert!(older.is_empty());
}

#[test]
fn what_the_program_refuses_is_told_by_kind() {
    let kind = |error: Error| {
        let rig = Rig::new();
        rig.gateway.fail_bars(error);
        venue(&rig)
            .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 3))
            .unwrap_err()
            .kind
    };
    let refused = |code, message: &str| Error::Refused {
        code,
        message: message.to_owned(),
    };
    assert_eq!(
        kind(refused(200, "No security definition has been found")),
        ErrorKind::UnknownSymbol
    );
    assert_eq!(
        kind(refused(354, "Requested market data is not subscribed")),
        ErrorKind::NotInPlan
    );
    assert_eq!(
        kind(refused(
            10167,
            "Requested market data is not subscribed. Displaying delayed"
        )),
        ErrorKind::NotInPlan
    );
    assert_eq!(
        kind(refused(
            162,
            "Historical Market Data Service error message: pacing violation"
        )),
        ErrorKind::RateLimited
    );
    assert_eq!(
        kind(refused(
            162,
            "Historical Market Data Service error message:HMDS query returned no data"
        )),
        ErrorKind::NoData
    );
    assert_eq!(
        kind(refused(321, "Error validating request")),
        ErrorKind::Refused(Some("Error validating request".to_owned()))
    );
    assert_eq!(
        kind(Error::NotRunning("127.0.0.1:7497".to_owned())),
        ErrorKind::NotListening
    );
    assert_eq!(kind(Error::Disconnected), ErrorKind::SignedOut);
    assert_eq!(kind(Error::TimedOut), ErrorKind::Interrupted);
    // The program is started and signed in by the person, so a later round may find it.
    let rig = Rig::new();
    rig.gateway.fail_bars(Error::NotRunning(String::new()));
    let error = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol("AAPL"), Timeframe::DAY_1, 3))
        .unwrap_err();
    assert!(error.is_transient());
    assert_eq!(error.kind.scope(), crate::error::Scope::Source);
}

#[test]
fn a_search_keeps_the_us_listings_priced_in_dollars_and_marks_the_funds() {
    let rig = Rig::new();
    rig.gateway.answer_shares(vec![
        share("AAPL", "APPLE INC", "NASDAQ", "USD", false),
        share("SPY", "SPDR S&P 500 ETF TRUST", "ARCA", "USD", true),
        share("BRK B", "BERKSHIRE HATHAWAY INC-CL B", "NYSE", "USD", false),
        // Listed elsewhere, or in another currency, or over the counter: not this source's markets.
        share("AAPL", "APPLE INC", "MEXI", "MXN", false),
        share("APC", "APPLE INC", "IBIS", "EUR", false),
        share("APLE", "APPLE HOSPITALITY", "PINK", "USD", false),
    ]);
    let found = venue(&rig).search_tickers(" apple ").unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::Search("apple".to_owned())]
    );
    let hits: Vec<_> = found
        .hits
        .iter()
        .map(|hit| (hit.symbol.as_str(), hit.full_symbol.as_str(), hit.etf))
        .collect();
    assert_eq!(
        hits,
        [
            // The names are as the program lists them, in capitals.
            (&*format!("AAPL{NAME_SEPARATOR}APPLE INC"), "AAPL", false),
            (
                &*format!("SPY{NAME_SEPARATOR}SPDR S&P 500 ETF TRUST"),
                "SPY",
                true
            ),
            (
                &*format!("BRK.B{NAME_SEPARATOR}BERKSHIRE HATHAWAY INC-CL B"),
                "BRK.B",
                false
            ),
        ]
    );
    assert!(found.hits.iter().all(|hit| hit.source == DataSource::Ibkr));
}

#[test]
fn a_class_share_is_searched_as_the_program_spells_it_whatever_the_person_typed() {
    for (typed, asked) in [("BRK.B", "BRK B"), ("brk-b", "brk b"), (" BRK/B ", "BRK B")] {
        let rig = Rig::new();
        rig.gateway.answer_shares(vec![share(
            "BRK B",
            "BERKSHIRE HATHAWAY INC-CL B",
            "NYSE",
            "USD",
            false,
        )]);
        let found = venue(&rig).search_tickers(typed).unwrap();
        assert_eq!(
            rig.gateway.asked(),
            [GatewayAsked::Search(asked.to_owned())],
            "{typed}"
        );
        assert_eq!(found.hits[0].full_symbol, "BRK.B");
    }
}

#[test]
fn an_empty_search_asks_the_program_nothing() {
    let rig = Rig::new();
    assert!(venue(&rig).search_tickers("  ").unwrap().hits.is_empty());
    assert!(rig.gateway.asked().is_empty());
}

#[test]
fn a_whole_contract_symbol_is_found_without_a_symbol_search() {
    let rig = Rig::new();
    let found = venue(&rig)
        .search_tickers("aapl261218c00200000")
        .expect("search");
    let hit = &found.hits[0];
    assert_eq!(hit.full_symbol, "AAPL261218C00200000");
    assert!(hit.symbol.starts_with("AAPL261218C00200000"));
    assert!(hit.symbol.ends_with("AAPL Dec 18 2026 200 Call"));
    assert!(rig.gateway.asked().is_empty());
}

#[test]
fn a_watchlist_round_is_one_question_and_a_share_without_a_price_is_left_out() {
    let rig = Rig::new();
    rig.gateway.answer_prices(vec![
        Price {
            ticker: "AAPL".to_owned(),
            last: 200.0,
            previous_close: Some(198.0),
            rth_last: Some(200.0),
            at_ms: OPEN,
            closed: false,
        },
        Price {
            ticker: "BRK B".to_owned(),
            last: 450.0,
            previous_close: None,
            rth_last: None,
            at_ms: OPEN,
            closed: true,
        },
    ]);
    let requests =
        ["AAPL", "BRK.B", "NOPE"].map(|text| QuoteRequest::plain(DataSource::Ibkr, text));
    let fetched = venue(&rig).fetch_quotes(Market::Spot, &requests).unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::Prices(vec![
            "AAPL".to_owned(),
            "BRK B".to_owned(),
            "NOPE".to_owned()
        ])]
    );
    let quotes = fetched.outcome.quotes;
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes["AAPL"].price, 200.0);
    assert_eq!(quotes["AAPL"].previous_day_price, Some(198.0));
    assert!(!quotes["AAPL"].market_closed);
    assert!(quotes["BRK.B"].market_closed);
    assert_eq!(quotes["BRK.B"].timestamp_ms, Some(OPEN));
}

#[test]
fn a_premarket_quote_carries_the_extended_trade_and_the_regular_close() {
    let rig = Rig::new();
    rig.gateway.answer_prices(vec![Price {
        ticker: "TSLA".to_owned(),
        last: 426.5,
        previous_close: Some(425.0),
        rth_last: Some(425.0),
        at_ms: OPEN,
        closed: false,
    }]);
    let fetched = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "TSLA")],
        )
        .unwrap();
    let quote = &fetched.outcome.quotes["TSLA"];
    assert_eq!(quote.price, 426.5);
    let extended = quote.extended.expect("a pre-market quote");
    assert_eq!(extended.session, ExtendedSession::Pre);
    assert_eq!(extended.price, 426.5);
    assert_eq!(extended.regular_close, 425.0);
    assert_eq!(extended.previous_close, None);
    // The regular close before the extended trade was Friday 2026-11-13 at 16:00 New York.
    assert_eq!(extended.regular_close_ms, session::close_ms(FRIDAY));
}

#[test]
fn a_postmarket_quote_moves_from_the_days_regular_close() {
    let rig = Rig::new();
    rig.clock.advance(std::time::Duration::from_secs(10 * 3600));
    rig.gateway.answer_prices(vec![Price {
        ticker: "TSLA".to_owned(),
        last: 430.0,
        previous_close: Some(425.0),
        rth_last: Some(428.0),
        at_ms: OPEN,
        closed: false,
    }]);
    let fetched = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "TSLA")],
        )
        .unwrap();
    let quote = &fetched.outcome.quotes["TSLA"];
    let extended = quote.extended.expect("a post-market quote");
    assert_eq!(extended.session, ExtendedSession::Post);
    assert_eq!(extended.price, 430.0);
    assert_eq!(extended.regular_close, 428.0);
    assert_eq!(extended.previous_close, Some(425.0));
    assert_eq!(extended.regular_close_ms, session::close_ms(FRIDAY + 3));
}

#[test]
fn a_regular_session_quote_has_no_extended_price() {
    let rig = Rig::new();
    rig.clock.advance(std::time::Duration::from_secs(4 * 3600));
    rig.gateway.answer_prices(vec![Price {
        ticker: "TSLA".to_owned(),
        last: 426.5,
        previous_close: Some(425.0),
        rth_last: Some(426.5),
        at_ms: OPEN,
        closed: false,
    }]);
    let fetched = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "TSLA")],
        )
        .unwrap();
    assert_eq!(fetched.outcome.quotes["TSLA"].extended, None);
}

#[test]
fn a_postmarket_quote_without_the_days_last_regular_trade_is_not_given_yesterdays_close() {
    let rig = Rig::new();
    rig.clock.advance(std::time::Duration::from_secs(10 * 3600));
    rig.gateway.answer_prices(vec![Price {
        ticker: "TSLA".to_owned(),
        last: 430.0,
        previous_close: Some(425.0),
        rth_last: None,
        at_ms: OPEN,
        closed: false,
    }]);
    let fetched = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "TSLA")],
        )
        .unwrap();
    assert_eq!(fetched.outcome.quotes["TSLA"].extended, None);
}

#[test]
fn an_extended_chart_keeps_the_premarket_bars_and_asks_for_the_extended_session() {
    let rig = Rig::new();
    let premarket_open = OPEN - (5 * 3600 + 30 * 60) * 1000;
    rig.gateway.answer_bars(minute_bars(premarket_open, 30, 8));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("AAPL").in_session(SessionMode::Extended),
            Timeframe::MINUTE_30,
            2,
        ))
        .unwrap();
    assert!(matches!(
        rig.gateway.asked()[0],
        GatewayAsked::Bars {
            session: SessionMode::Extended,
            ..
        }
    ));
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [
            premarket_open + 6 * 30 * MINUTE,
            premarket_open + 7 * 30 * MINUTE
        ]
    );
}

#[test]
fn a_program_that_is_not_running_fails_the_round_for_the_venue() {
    let rig = Rig::new();
    rig.gateway
        .fail_prices(Error::NotRunning("127.0.0.1:7497".to_owned()));
    let error = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "AAPL")],
        )
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::NotListening);
}

#[test]
fn a_stock_listing_names_the_company_and_exchange_for_us_dollar_shares_only() {
    let rig = Rig::new();
    rig.gateway.answer_shares(vec![
        share("BRK B", "BERKSHIRE HATHAWAY INC-CL B", "NYSE", "USD", false),
        share("AAPL", "APPLE INC", "NASDAQ", "USD", false),
    ]);
    assert_eq!(
        venue(&rig).stock_listing("BRK.B").unwrap(),
        Some(StockListing {
            company: "BERKSHIRE HATHAWAY INC-CL B".to_owned(),
            exchange: Some("NYSE".to_owned()),
        })
    );
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::Search("BRK B".to_owned())]
    );

    let rig = Rig::new();
    rig.gateway
        .answer_shares(vec![share("AAPL", "APPLE INC", "NASDAQ", "USD", false)]);
    assert!(venue(&rig).stock_listing("AAPL").unwrap().is_some());

    // A foreign or non-dollar listing is not a stock this source charts, even if the program
    // lists it under the same ticker.
    let rig = Rig::new();
    rig.gateway
        .answer_shares(vec![share("APC", "APPLE INC", "IBIS", "EUR", false)]);
    assert_eq!(venue(&rig).stock_listing("APC").unwrap(), None);

    let rig = Rig::new();
    rig.gateway
        .answer_shares(vec![share("AAPL", "APPLE INC", "NASDAQ", "USD", false)]);
    assert_eq!(venue(&rig).stock_listing("NOPE").unwrap(), None);
}

#[test]
fn option_bars_are_asked_by_their_own_symbol_and_contract() {
    let rig = Rig::new();
    rig.gateway.answer_option_bars(minute_bars(OPEN, 1, 3));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("AAPL261218C00200000"),
            Timeframe::MINUTE_1,
            3,
        ))
        .unwrap();
    let contract = option::parse("AAPL261218C00200000").expect("contract");
    match &rig.gateway.asked()[0] {
        GatewayAsked::OptionBars {
            symbol,
            contract: asked,
            length,
            before_ms: None,
            ..
        } => {
            assert_eq!(symbol, "AAPL261218C00200000");
            assert_eq!(asked, &contract);
            assert_eq!(*length, Timeframe::MINUTE_1);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        candles
            .iter()
            .map(|candle| candle.open_time)
            .collect::<Vec<_>>(),
        [OPEN, OPEN + MINUTE, OPEN + 2 * MINUTE]
    );
    assert_eq!(candles[0].close, 100.5);
    assert_eq!(candles[0].volume, 100.0);
}

#[test]
fn option_bar_failures_are_classified_like_shares() {
    let rig = Rig::new();
    rig.gateway.fail_option_bars(Error::Refused {
        code: 200,
        message: "No security definition has been found".to_owned(),
    });
    let error = venue(&rig)
        .fetch_candles(&CandleRequest::latest(
            &symbol("AAPL261218C00255000"),
            Timeframe::MINUTE_5,
            3,
        ))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::UnknownSymbol);
}

#[test]
fn option_contracts_and_shares_are_quoted_in_one_round() {
    let rig = Rig::new();
    rig.gateway.answer_option_prices(vec![OptionPrice {
        symbol: "AAPL261218C00200000".to_owned(),
        last: 4.35,
        previous_close: Some(4.1),
        bid: Some(4.3),
        ask: Some(4.4),
        at_ms: OPEN,
        closed: false,
    }]);
    rig.gateway.answer_prices(vec![Price {
        ticker: "AAPL".to_owned(),
        last: 201.5,
        previous_close: Some(199.0),
        rth_last: Some(201.5),
        at_ms: OPEN,
        closed: false,
    }]);
    let requests = [
        QuoteRequest::plain(DataSource::Ibkr, "AAPL"),
        QuoteRequest::plain(DataSource::Ibkr, "AAPL261218C00200000"),
    ];
    let fetched = venue(&rig).fetch_quotes(Market::Spot, &requests).unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [
            GatewayAsked::OptionPrices(vec!["AAPL261218C00200000".to_owned()]),
            GatewayAsked::Prices(vec!["AAPL".to_owned()]),
        ]
    );
    let quotes = fetched.outcome.quotes;
    assert_eq!(quotes.len(), 2);
    assert_eq!(quotes["AAPL"].price, 201.5);
    assert_eq!(quotes["AAPL"].previous_day_price, Some(199.0));
    let contract = &quotes["AAPL261218C00200000"];
    assert_eq!(contract.price, 4.35);
    assert_eq!(contract.previous_day_price, Some(4.1));
    assert_eq!(contract.bid, Some(4.3));
    assert_eq!(contract.ask, Some(4.4));
    assert_eq!(contract.timestamp_ms, Some(OPEN));
    assert_eq!(quotes["AAPL"].bid, None);
    assert_eq!(quotes["AAPL"].ask, None);
}

#[test]
fn a_program_that_is_not_running_fails_an_option_price_round_for_the_venue() {
    let rig = Rig::new();
    rig.gateway
        .fail_option_prices(Error::NotRunning("127.0.0.1:7497".to_owned()));
    let error = venue(&rig)
        .fetch_quotes(
            Market::Spot,
            &[QuoteRequest::plain(DataSource::Ibkr, "AAPL261218C00200000")],
        )
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::NotListening);
}

#[test]
fn an_option_chain_is_asked_for_and_mapped_contract_by_contract() {
    let rig = Rig::new();
    let listed = FRIDAY + 7;
    let expiry = FRIDAY + 28;
    rig.gateway.answer_option_chain(OptionChainData {
        underlying: "AAPL".to_owned(),
        underlying_price: Some(201.5),
        expiries: vec![FRIDAY, listed, expiry],
        expiry: Some(listed),
        calls: vec![OptionChainQuote {
            symbol: "AAPL261218C00200000".to_owned(),
            strike: 200.0,
            last: Some(4.35),
            bid: Some(4.3),
            ask: Some(4.4),
            volume: Some(1200),
            open_interest: Some(5400),
            implied_volatility: Some(0.25),
            in_the_money: true,
        }],
        puts: vec![OptionChainQuote {
            symbol: "AAPL261218P00180000".to_owned(),
            strike: 180.0,
            last: Some(1.2),
            bid: None,
            ask: None,
            volume: None,
            open_interest: Some(300),
            implied_volatility: None,
            in_the_money: false,
        }],
    });
    let chain = venue(&rig).fetch_option_chain("aapl", None).unwrap();
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::OptionChain {
            underlying: "AAPL".to_owned(),
            expiry: None,
        }]
    );
    assert_eq!(
        chain,
        OptionChain {
            underlying: "AAPL".to_owned(),
            underlying_price: Some(201.5),
            // Friday the 13th had already ended at the venue's clock (Monday noon).
            expiries: vec![listed, expiry],
            expiry: Some(listed),
            calls: vec![OptionQuote {
                symbol: "AAPL261218C00200000".to_owned(),
                strike: 200.0,
                last: Some(4.35),
                bid: Some(4.3),
                ask: Some(4.4),
                volume: Some(1200),
                open_interest: Some(5400),
                implied_volatility: Some(0.25),
                in_the_money: true,
            }],
            puts: vec![OptionQuote {
                symbol: "AAPL261218P00180000".to_owned(),
                strike: 180.0,
                last: Some(1.2),
                bid: None,
                ask: None,
                volume: None,
                open_interest: Some(300),
                implied_volatility: None,
                in_the_money: false,
            }],
        }
    );
}

#[test]
fn an_option_chain_of_a_share_class_asks_for_its_displayed_id_and_passes_the_expiry() {
    let rig = Rig::new();
    rig.gateway.answer_option_chain(OptionChainData {
        underlying: "BRK.B".to_owned(),
        underlying_price: Some(470.0),
        expiries: vec![FRIDAY],
        expiry: Some(FRIDAY),
        calls: Vec::new(),
        puts: Vec::new(),
    });
    let chain = venue(&rig)
        .fetch_option_chain("brk b", Some(FRIDAY))
        .unwrap();
    assert_eq!(chain.underlying, "BRK.B");
    assert_eq!(
        rig.gateway.asked(),
        [GatewayAsked::OptionChain {
            underlying: "BRK.B".to_owned(),
            expiry: Some(FRIDAY),
        }]
    );
}

#[test]
fn option_chain_failures_are_classified_by_the_program_error() {
    let rig = Rig::new();
    rig.gateway.fail_option_chain(Error::Refused {
        code: 354,
        message: "Requested market data is not subscribed.".to_owned(),
    });
    let error = venue(&rig).fetch_option_chain("AAPL", None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotInPlan);

    let rig = Rig::new();
    rig.gateway
        .fail_option_chain(Error::NotRunning("127.0.0.1:7497".to_owned()));
    let error = venue(&rig).fetch_option_chain("AAPL", None).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotListening);
}
