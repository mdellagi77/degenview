# Interactive Brokers (Trader Workstation / IB Gateway)

`DataSource::Ibkr` charts and prices **US shares, funds and their options** from the person's own Trader Workstation
(TWS) or IB Gateway, through its API socket. The program holds the sign-in to Interactive Brokers, so
the app keeps **no key, token or password** for it, and it never places an order (market data only;
live trading is Settings ▸ Brokers). What the person sees is what their market data subscriptions
allow: real-time where they subscribe, delayed otherwise (the connection asks for
`DelayedFrozen`, which is real-time when subscribed and delayed when not).

## Shape

| Piece | Where |
| --- | --- |
| The source, its natives (1m 5m 15m 30m 1D), grid (`Grid::UsEquities`), grammar (`BRK.B`) | `crates/market-core` (`source.rs`, `natives/mod.rs`, `grammar/ibkr.rs`) |
| The port: `Gateway { check, bars, search, prices, option_bars, option_prices, option_expiries, option_contracts, option_marks }` and its typed answers (a bar request's session, a share's last regular-hours trade `rth_last`) | `crates/market/src/ports/gateway.rs`; `FakeGateway` in `ports::fakes` |
| The venue: candles (paged by `kline_endpoint`), search, quotes, option chains, the program's error codes → `ErrorKind` | `crates/market/src/ibkr/` |
| The real client (`ibapi`, blocking, no async runtime), connection, pacing, kept bars, option streams and chains | `src/service/wiring/gateway/` |
| The one setting, `ibkr.connection` (host, port; this computer only) | `service::ibkr`, Settings ▸ Market Data ▸ Interactive Brokers (`ui::settings::ibkr`) |

The market crate has no network: a venue test gives it a `FakeGateway`. Only `service::wiring::gateway`
names `ibapi`.

## What it serves

- **Stocks and ETFs on SMART, in USD, regular session and pre/post market** (04:00 to 20:00 New
  York, `has_extended_hours`). No non-US listings, forex or futures yet. Options are those of US
  shares and funds, in the regular session only (see Options).
- **Natives** 1m, 5m, 15m, 30m, 1D. Hours, weeks and months fold from half hours and days on the
  session grid. IBKR's own `1 hour`, `1 week` and `1 month` bars are **not** used: how they align with
  `Grid::UsEquities` was not measured. IBKR's extended-hours bars are asked with
  `TradingHours::Extended` (its `useRTH=false`), on `Grid::UsExtended`, when a chart shows the
  pre/post session. Options have no end-of-day bars on the program, so a contract's natives are 1m
  to 30m and its days fold from half hours.
- **Ids.** The program writes a share class with a space (`BRK B`); the id is `BRK.B` (`wire::ticker`,
  `wire::id`).
- **Days** are dated by the program as `YYYYMMDD`; the venue puts them on the UTC midnight of their
  trading date (`Stamp::Day`). Intraday bars are epoch seconds.
- **Search.** `matching_symbols`, then `contract_details` (once per share, kept) for the company name
  and whether it is an ETF (`stockType`). Only USD listings on US primary exchanges are kept
  (`US_EXCHANGES`); OTC and Pink are not. A whole option contract symbol (`AAPL261218C00200000`)
  is itself a hit, offered only while the program answers.
- **Prices.** One short market data stream per share (not a snapshot: snapshots can be charged), the
  last trade and the previous close, plus the program's last regular-hours trade (generic tick 318,
  `LastRthTrade` tick 57), read for up to 3 s. The watchlist asks every 15 s. Outside the regular
  session the last trade can be a pre- or post-market trade: the venue turns it into an
  `ExtendedQuote` against that regular close, as the other stock sources do, so a watchlist row
  shows the regular close and change with the extended price beside them. The chart's regular
  session shows the same extended price line while the session is shut, and switching its session
  to Extended loads the pre/post bars.
- **Options.** A contract's OCC symbol names its root, expiry, right and strike; see
  [Options](#options). An unavailable connection or refused subscription comes back as the typed
  program error, letting the Broker page fall back to Yahoo Finance.

## Options

Contracts are named by their OCC symbol, as for Yahoo Finance and Alpaca (`DataSource::lists_options`);
to the program that is its local symbol with the root padded to six (`bars::contract`).

- **Chain** (`crates/market/src/ibkr/options.rs`): dates from the program's option parameters
  (standard multiplier 100 only), one date's contracts from `contract_details` (adjusted roots such as
  `AAPL1` are left out). Only the 40 contracts nearest the share's price are marked (bid, ask, last,
  volume, open interest and the model implied volatility when the program computes one), one short
  stream each, as the program limits streams; the others list their strike alone.
- **Bars.** The program has no end-of-day bars for options, so a contract's natives are 1m to 30m
  and its days fold from half hours. History is asked three times further back than a share's, as a
  thin contract has bars missing. A request is never longer than 365 days (the program wants years
  past that).
- **Watchlist quotes.** Option prices come from one concurrent round of streams for the contracts'
  last trade, previous close, bid and ask, read for up to 3 s together. A watchlist holding option
  contracts shows Bid and Ask columns beside Last unless its columns were chosen by hand.
- Contracts carry no delay mark, as shares carry none: the account's subscriptions decide.
- A share class (`BRKB` in a contract's root) does not reopen its chain from a chart.

## Connection

- With no port saved the app tries `127.0.0.1` on **7496** (TWS live), **7497** (TWS paper),
  **4001** (Gateway live) and **4002** (Gateway paper), in that order. A saved host and port are the
  only address tried. The connection is direct (no proxy), as it is a program on the same computer.
- Client ids 4300 to 4309, the first the program does not refuse as in use.
- A failed connection is believed for 4 s, so a picker search without TWS running does not retry at
  every key press. Nothing reaches the person unless they asked for Interactive Brokers: the picker
  reports `NotListening` and `SignedOut` only for a search naming it (`notice::empty_list_failure`);
  a chart says `ErrorKind::NotListening` ("Start Trader Workstation…") or `SignedOut`.
- `ibapi` reconnects a lost connection by itself (twenty attempts, up to 30 s apart) and a request made
  meanwhile waits for that. The gateway therefore drops a connection that is not up
  (`Client::is_connected`) and connects afresh, which answers "not running" at once or finds the
  program again; the wait for a first answer is in 2 s slices that check the link. Without this a
  chart whose program was closed spun for minutes (found with the fake, 2026-12-23). The program's
  calls run on a lane of their own (`work_queue`, as MetaTrader's), so waiting for it never holds
  the general workers other providers' charts use.
- The program asks the person to accept a new API client the first time (unless 127.0.0.1 is a trusted
  IP). Leave **Read-Only API** on.

## The program's limits (kept by the gateway, not the venue)

- History requests are spaced 450 ms apart (the program refuses identical requests inside 15 s, more
  than 6 per contract in 2 s, and 60 small-bar requests in 10 minutes).
- The newest bars of a chart come from **one `keepUpToDate` request per chart, bar size and session**
  (`bars::Live`): the first ask sends it and waits for the bars; later asks (the chart refreshes every
  5 s) are served from what it streamed since. At most 6 are kept, each dropped after 150 s unasked;
  asking for more bars than it holds replaces it.
- TWS updates a kept request every 5 s while its market trades. Without real-time permission it
  sends the first bars and then nothing, with no error, so a request that has been silent for 60 s
  while the market is open is replaced (`bars::Patience`).
- Older pages are one request each, `ending` where the chart's oldest bar begins.
- Duration is asked as whole days with two to spare for holidays (`bars::duration`), counted on a
  regular or extended session's length and capped at 365 days; the venue keeps the newest `count`.
- An option chain keeps at most 40 contracts streaming at once, choosing the strikes nearest the
  underlying's price on a wide chain, and drops every subscription when its 4 s collection ends.
  An option price round keeps every contract of the batch streaming at once and waits up to 3 s for
  the round, like a share's stream, collecting bid and ask with the last trade and previous close.

## Trying it without an account: the fake Trader Workstation

`service::wiring::gateway::fake_tws` is a TCP server that speaks the part of the API protocol the
gateway uses (`ibapi` 6.2, protobuf frames, server version 228): handshake, client ids, symbol
search, contract details, history with `keepUpToDate` (regular and extended-hours bars), market data
with delayed and refused cases and pre/post-market ticks (including `LastRthTrade`), option chains
with synthetic expiries, strikes, quotes, volume, open interest and model computations, the
program's error codes, a dropped connection. Its prices are a function of time,
so every bar
size is exactly made of the 1 minute bars it holds, in shares. `fake_tests.rs` runs the real
`TwsGateway` against it on loopback in `cargo test`; `cargo run --example fake_tws -- 7497` runs
the same server as a program, for a person or a virtual machine to point Settings ▸ Market Data ▸
Interactive Brokers at (`--delayed`, `--refuse-data`, `--pacing=SECONDS`, `--now=UNIX_SECONDS` change what it
does; `--start=UNIX_SECONDS` starts the clock there and lets it run, for watching a session go by).

What it proves: the client and the gateway agree on the wire, the pacing and the kept live bars
work, errors reach the venue typed. What it cannot prove: anything about Interactive Brokers' own
data or behaviour. Its sessions are New York's with the full holidays but no half days; it was
written from `ibapi`'s decoders, so a protocol detail the real program does differently would be
copied into both. The first run it was used on found one real bug (a last price sent with its size
reaches the client as `TickTypes::PriceSize`, which the price reader ignored).

Volumes are in shares: `ibapi` pins the program's `MARKET_DATA_VOLUMES_IN_SHARES` at server version
220, and the client asks for 213 to 228, so a current program sends shares (lots only on older ones).

## Not verified against a live program

This was written from `ibapi`'s documented wire facts and its source; no TWS or IB Gateway was
available when it was built (the fake above stands in for the wire). **Check on first live run:** volume units against TradingView (shares,
not lots, as the server version implies); the open of a daily bar; that the `DelayedFrozen` switch returns delayed prices without a
subscription; history depth for 1m/5m; whether 1h/1W/1M could be native; the previous close tick
(`Close`) before the open; the pre/post-market `Last`, `LastRthTrade` (tick 57, generic tick 318)
and `Close` tick values and `useRTH=false` extended-hours history; the connection prompt wording;
pacing under a long paged history; options: the OCC symbol root/expiry spelling, the
`reqSecDefOptParams` chain fields and
`option_contracts` contract-details rows, TickOptionComputation tick types and values (10–13/80–83),
option volume/open-interest generic ticks (100/101 → 29/30 and 27/28), option bid/ask ticks on the
price streams and the 40-contract stream cap against the account's market-data lines.
Compare candles with TradingView (`NASDAQ:AAPL`) before calling it done, as for any new market.
