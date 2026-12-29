# Live trading (brokers)

DegenView can trade for real through a broker, next to paper trading. All of the exchange-facing
work lives in a separate crate, [`degenview-brokers`](https://github.com/degenview/brokers),
pinned in `Cargo.toml` to one exact crates.io version. This page is about how the application uses
it. What was verified against each exchange, and what was not, is in the crate's own `docs/` (for
Coinbase: `docs/coinbase.md`; for Binance spot: `docs/binance.md`).

Read this with [Market data](agent-guides/market-data.md) (the data a chart shows is not the
price an order trades at) and [iCloud Sync](icloud-sync.md) (nothing here syncs).

Venues that hold positions on margin (BingX Futures, read only) are described in
[Futures trading](futures-trading.md).

## The rules

* **Real money.** Correctness and secrecy come before convenience. Live trading is visibly
  different from paper trading everywhere it appears.
* **The exchange is the source of truth.** Balances, orders and fills are what the broker last
  said. Nothing in the app invents or removes one: a cancel is a *request*, an order leaves the
  working set only when the broker reports it finished.
* **No broker is named in the app's broker layers.** `host/broker/mod.rs`,
  `service/keychain/broker_secrets.rs` and `ui/settings/brokers.rs` draw everything from the
  crate's registry and each broker's descriptor; a test fails if one names an exchange. Adding a
  broker is a change to the crate (see its `docs/adding-a-broker.md`), plus enabling its Cargo
  feature here.
* **No side doors.** Pine scripts, alerts, webhooks and MCP have no path to a broker: a test fails
  if anything under `mcp/`, `pine/`, `pine_studio/` or the alert and Settings hosts mentions the crate
  or the host. A future automated-trading feature needs its own design and its own permission.
* **No funds movement.** The app asks for no permission that moves funds, and warns when a key has
  it.

## Where things live

| Piece | Where |
| --- | --- |
| Credentials | Operating system secret store, app-only group `es.nico.degenview.broker`: `service/keychain/broker_secrets.rs` (the crate's `SecretStore`). Read when connecting, never at startup for a user who has none. **Every read, write and removal runs on one secrets thread owned by `BrokerHost`** (a queue, so a save followed by a removal cannot swap), never on the interface thread: the OS store may prompt or hang. `connection()` reads only what that thread last learned (a key shows as saved once the store has answered). A removal waits behind an unanswered Keychain prompt on the same queue; the connection itself stops at once. Never SQLite, never iCloud, never a log. |
| Unconfirmed orders | Local-only setting `broker.pending` (`host/broker/mod.rs::store_journal`: the crate's `BlobJournal` over that one setting): written **before** an order is sent, so a restart cannot lose an order that may be live. An unreadable record is an error, never "nothing pending". Every record carries the **account** (the portfolio) that sent it and is keyed by `(broker, account, client order id)`; only a session on that account shows, looks up, settles, retries or deletes it. Records of another account, and records from before they carried one, are left untouched and counted ("1 unconfirmed order belongs to a different account"); they are checked when that account connects again. |
| Choices about trading | Local-only setting `broker.prefs`. |
| Connections | `host/broker/mod.rs::BrokerHost`: one per process, shared by every window, **outside the paper-trading lock**. Each connection's runtime runs on its own thread and publishes `Arc` snapshots; the UI never calls the network. Every request for a connection (a new key, the saved key at startup, Disconnect) takes a number, and a start may publish its runtime only if its number is still the broker's current one, so a Disconnect, or a newer key, always has the last word over a start that was still waiting on the Keychain prompt or the store. |
| Which venues are on | `host/trading/mod.rs::TradingHub` is the **only owner of a venue's lifecycle**: `enable`, `connect(id, credentials)` (save the key, connect, remember the venue as enabled) and `disable` (forget the choice, stop the connection, remove the key). Settings calls these, not `BrokerHost`: disconnecting only the host left a key-less broker (the sandbox) in `trading.enabled`, so it reconnected at the next start. `connect` and `disable` return a polled `Operation` (the answer of the secret store), shown as "Saving the key…" / "Removing the key…". |
| Proxy | Live trading follows Settings ▸ Network like every other connection: `host/broker/mod.rs::production_env` gives the crate `Env::with_network(BrokerNetwork)` (`service/net/proxy/broker.rs`, see [Network proxy](network-proxy.md)). The crate asks for the route before every request and reconnects its account stream when the route changes; a loopback mock exchange stays direct. |
| Redraws | `BrokerHost::revision()` is compared once a frame in `TabState::tick_quotes`, which repaints every tab window. |
| Settings | Settings ▸ Brokers (`ui/settings/brokers.rs`): connect (the key is checked with reads only, then saved), permissions, Disconnect, and the IBKR statement's Flex query id and token (`ui/settings/ibkr.rs`). |

## Connecting

Settings ▸ Brokers shows a card per broker. The broker's own setup steps say how to create a key
(and to leave Transfer off). **Connect** checks the key by connecting with reads only: nothing is
placed or changed. If it works, the key is saved to the secret store, the connection starts, and the
fields are emptied; a pasted private key is never left on screen (the field shows only its length).
A key that can move funds gets a warning; a key that can only view says so, and orders are not
offered. **Disconnect** removes the key from this Mac and stops the connection. It does not revoke
the key at the broker, and orders already placed stay live there; the dialog says both. If the
operating system refuses to remove the key, Disconnect still stops the connection but says plainly
that the key is **still stored** and will connect again when the app starts (it is never reported as
removed). Removing a key that is not stored counts as removed.

## The panel

The Paper Trading panel is the trading panel: when a broker is connected, a "Trade on" switch
(Paper | Coinbase...) appears above it, per tab (the workspace's `TradeSide`, never saved: a tab
starts on paper). On a live venue the panel is `ui/broker/panel.rs`, with an amber rule and a
`LIVE · NAME` badge (`ui/broker/badge.rs`; amber is not the buy/sell colour and never blue) that
paper trading never uses. The paper account is only created while the venue is Paper, and paper
overlays on charts are hidden while it is live.

It draws what the venue last said (`TradingBackend`) and nothing else, so every window shows the same state.

* **Orders**: working orders and the ones that just finished (dimmed), plus *unconfirmed* sends. Pick
  rows to cancel several at once. A cancel marks the row "Cancel requested" and leaves it listed until
  the broker confirms; an order that filled during the cancel says so.
* **History** (finished orders, filterable, paged; read again when the tab is opened and whenever an order
  starts or stops working, so it never lags the Orders tab, and the list stays on screen while the new
  first page loads), **Fills** (the snapshot's recent fills, older ones
  on request) and **Balances** (available and held, never a dollar value that was not read from the
  broker).
* A banner says when the connection is down (what is shown may be out of date and new orders are
  paused), when the key was revoked, and when it can view but not trade.

## Ordering

**New order** opens the ticket for the focused chart's market, if the chart's data source is the
broker's: `Broker::resolve_market` maps it, and a chart whose data comes from anywhere else is
refused with a sentence, never traded on a similar market. The order sheet (`ui/trade/order_sheet.rs`, rules in the crate's
`model::ticket`, words in `model/broker/ticket.rs`) takes the market's rules and the best bid and ask from the broker, not the
chart, and says so. It offers only what the market allows. Text is parsed exactly (`0.001` stays
`0.001`); a value off the market's increment is reported with the nearest valid value and **never
rounded**. The broker's own preview (fees, total, warnings, refusals) replaces the estimate when it
arrives.

**The broker's preview is required.** Review is enabled only on a *fresh, accepting* preview of the
order exactly as it stands (the crate's `model::preview::preview_gate`): no answer yet, a failed preview, a
preview that lists problems, or one older than a minute all leave it off. A failed preview says so
and offers "Try again". The broker's create endpoint does not require a preview, so this is this
application's rule, not Coinbase's. Orders are also paused while the record of unconfirmed orders
cannot be read (below).

**An order goes to the account it was reviewed against.** The sheet reads the account and the
connection once (`TradingBackend::binding`: the portfolio id and the runtime's generation) and uses it for
the preview, the review and the send. If either changes while the dialog is open (another key, another
portfolio) the review closes, "The account changed... Nothing was sent", and the venue refuses the old
review should anything still send it; the crate's runtime checks the account again on its own thread
before recording or sending anything. The account is shown with the last characters of its id, so two
"Default portfolio" accounts read differently. A review whose preview has aged past a minute while
the dialog was open is dropped too.

Review opens a confirmation with the account, market, side, type, size, price and **the broker's
estimated total, fee and average price and any note it attached**, taken from the preview of exactly
this order (not from the best prices the app last saw). A **market order, an edit and Cancel all always ask**; confirming a limit or stop-limit order, or a
single cancel, is a setting (Settings ▸ Brokers; the defaults ask for orders and do not ask for a
single cancel). The dialog starts with no button focused, so a stray Enter sends nothing. The order
is then handed to the runtime, which records it in the pending journal before it sends it, sends it
once, and shows it as *Sending* / *Unconfirmed* until the broker lists it. A lost order the broker still does not
list after two minutes is removed and announced as not placed (`NoticeKind::NotPlaced`), once.

## Editing and cancelling

The pencil edits an open limit or stop-limit order's price and size **in place** (the broker's edit).
"Review change" follows the same rule as the ticket: only a fresh, accepting `edit_preview` of the
exact change enables it, and the confirmation shows the broker's total and fee. The sheet always
shows the order as it is **now** (a fill or an edit made elsewhere while it is open updates it), the
preview is asked for again when the order changes, and the amend carries the fingerprint of the order
that was reviewed: if the order changed in between, nothing is sent and the order is read again. The pencil is
disabled, with the reason, for anything else. Cancel-and-replace is not
offered anywhere. The confirmation says the order can still fill at its old terms until the change
is applied and that a new price may lose its place in the queue.

## When the record of unconfirmed orders cannot be read

Orders sent and not yet confirmed are kept in the local `broker.pending` setting. If it cannot be
read (damaged data, a locked store), orders that may be live could be missing from every list, so the
runtime publishes `journal_error`, the panel shows it, and **no new order is accepted** (the ticket,
the chart's buttons and the runtime all refuse, each with the reason). Reading, cancelling and editing
keep working, so a user can always get out. The runtime tries to read the record again on every
reconcile round and lifts the block by itself. An order the broker accepted stays on screen and on
record even if the record cannot be closed, and is closed on a later round. A cancel whose answer was
lost shows as "not confirmed" and the order is read again.

## Notifications

Orders placed, partly filled, filled, cancelled, expired or rejected produce a message at the foot of
the focused tab and a system notification, once each (the crate's book deduplicates replays, and the
orders already open when a connection starts are not announced). Settings ▸ Brokers turns them off
(`broker.prefs`, local to this Mac).

## Trading from a chart

With a broker as the tab's venue, a chart whose data comes from **that broker's own source** (the
descriptor's `market_source`: a Coinbase chart for Coinbase) gets live controls; every other chart is
left alone, and the menu says why instead of trading a similar market. The rules are pure
(`model/broker/chart.rs`); `workspace/trade/broker.rs` fills each card each frame.

* **Header SELL / BUY** show the broker's own best bid and ask (read for as long as a card shows them,
  every two seconds, never for a chart nobody is looking at: `BrokerHost::want_quote`, which hands it to
  the connection's `BrokerRuntime::want_quote`; the cache and the freshness rule are the crate's
  `model::quotes`), never the
  chart's last price, which is another feed's. A price is shown only if it is fresh both here (ten
  seconds since it arrived) and by the exchange's own time on it: a price that sat on the way is not
  stamped as new (a time in the future, from a clock that is behind, is not hidden; a price with no
  time at all is an error). A clock more than ten seconds ahead of the exchange's hides prices. They open the ticket; nothing is placed from them.
  Greyed, with the reason as the tooltip, when orders are not possible (reconnecting, view-only key,
  market not tradable, replay).
* **Order lines**: one per working order, on the chart's price scale, tagged `LIVE`. A line is the
  order *as the broker has it*. ✕ asks to cancel (the single-cancel setting decides whether it asks
  first) and the line stays, marked "cancel requested", until the broker confirms. Clicking the pill
  opens the edit sheet. **Dragging** shows where the line would land (on the market's price step) and,
  on release, opens the edit sheet with that price: the broker is asked nothing until the user has
  seen the preview and approved the change. Escape drops the proposal; the line only moves when the
  broker's order changes. A line that cannot be edited (not open, a stop-limit the broker will not
  edit, a cancel in progress) cannot be dragged.
* **Right-click** adds "Live · Buy / Sell … at market / limit @ price / stop-limit @ price" entries in
  place of the paper ones. They open the ticket filled in from the click (the price is put on the
  market's price step, exactly), never place an order. Greyed with the reason when it could not be
  placed from this chart, and the price entries are greyed on a Renko, Kagi, Heikin Ashi... chart,
  whose prices are constructed, not traded.
* **Replay** refuses all of it: the pills and menu entries are greyed, a ticket that is open when a
  replay starts is closed unsent, and a line cannot start an edit. Cancelling stays possible.
* The ticket, the edit sheet and the cancel question are drawn by the workspace even when the trading
  panel is closed, so starting an order from a chart does not need the panel.
* Live orders are **never** drawn into a shared snapshot of the chart.
* Every window showing the market draws the same lines from the same snapshot; an order placed in
  one appears in all of them, once, and a cancel updates every one.

## IBKR statements (read-only)

Nothing here trades. The Broker tab opens directly on IBKR's page once its Flex query id and token
are saved, since Interactive Brokers is the only broker it reads so far. With nothing set up it opens
a picker of the brokers the app can read a statement from, and picking one shows its page. Either way
the page states the open positions and the fills of an Interactive Brokers **Flex statement**, which
IBKR builds when asked, with the user's own query id and Flex Web Service token. Both are entered in
**Settings ▸ Brokers**, whose card says
where IBKR's site has both and wears the broker's own mark (`assets/broker_logos/`). Once both are
saved the app reads the first statement by itself; the Refresh button beside Remove token, and the
tab's bar, read it again. Returning to the Broker tab — the first time it opens, when it is shown
again after another tab, or when its window gets the focus back — reads it too, at most once every
five minutes measured from the last attempt, a failed one included, so a tab that is merely drawn
frame after frame never asks. Removing the token forgets the statement too: the page returns to its empty
state and charts lose the account's cost-basis lines, fill arrows and option bands, since nothing can
be read again without it. The pages live in `ui/brokers/` (`picker.rs`, and `ibkr/` beneath it),
which is not `ui/broker/`, the live trading panel.

**The account's positions as a watchlist.** Settings ▸ Brokers' IBKR card also offers **Track my
positions in a watchlist**: a stock joins the list while the account holds it, and so does the stock
under any option the account holds (a long option's contract is read for its underlying's ticker).
The option's own contract joins after the shares, as a market of its own (`AAPL261218C00200000`),
but only when its underlying is one the app charts — an index option such as SPX has no stock here,
so neither it nor its contract is a row. A closed trade adds nothing, and a position whose premium
is not in dollars is on a venue the app has no market for. Each row leaves when the position does.
The tickers are checked against the provider chosen there — Interactive Brokers first (through the
TWS/IB Gateway connection set in Settings ▸ Interactive Brokers), then Yahoo Finance (no key) or
Alpaca (a key); a choice of Interactive Brokers that cannot be reached, or Alpaca with no key saved,
falls back to Yahoo Finance, and the card says so. A share class is written the way that provider
writes it (`BRK-B` on Yahoo, `BRK.B` on Alpaca and IBKR). Option contracts are kept on the same
provider as their underlying too, since IBKR's market-data venue serves options as well as shares
and funds. Only US listings
have a market in this app: bonds and other venues are left out rather than shown as a lookalike. The list is named **IBKR Positions**, can be renamed and copied, and is kept by
the app: it cannot be deleted by hand, and the switch is how it goes. It is rewritten only when the
statement says something new, so reading the same statement again writes nothing; its rows are
quoted by the ordinary watchlist feed of the provider they are on (IBKR's connection or Yahoo
Finance), not by IBKR's statement — option contracts are as late as that provider's option feed is.
An option list using the default columns adds Bid and Ask beside Last, from IBKR's option stream. A
list's rows are the statement's, so the list is as fresh as the last statement read. The list
exports and imports as text like any other, contract symbols included.

The page is three tabs under its heading, with the tab bar kept above the scrolling content:
**Account** (the account's value and its year to date, then Recent activity, the rows no chart takes
and the raw query panel at the foot), **Shares** and **Options**. A share card is one stock holding,
added up over its lots; an option card is one leg, sold or bought, and no card mixes the two. The
options tab carries the options dashboard, the Expiries summary and the contracts the statement
closed under them. The dashboard splits into **Sold options** and **Bought options**, each group drawn
only when it has a card and each ordered by the options' sort on its own. Both dashboards lay out in
two columns once the page is wide enough for a readable card each, and three on a window wide enough
for a third. The Shares and Options tabs each
carry their own filter for a ticker or name. The page prices every market figure from three sources:
the app's live quote first, the option chain's last trade or underlying price next, and the
statement's own mark only as the last resort. A figure taken from the statement is drawn with a
**Stale** badge and the time the statement was read; a live or chain price carries no such mark. A
price no source carries is left as a dash rather than guessed. The account value, cash, year to date,
cost basis, break-even, premium and assignment remain statement facts; there is no live feed for
them. The options dashboard says where the prices come from in notes under its cards.

An option card also states **delta, gamma, theta and vega**, per share and signed by the side held: a
sold call's delta is negative and its theta positive, a bought call's the other way round. (One
contract stands for a hundred shares, so the contract's own delta is a hundred times the figure on the
card; a position's is the contract's times its contracts and side.) The figures come from
Barone-Adesi and Whaley's American approximation over Black-Scholes-Merton, with the
contract's implied volatility from the chain of its underlying and expiry. The page asks Interactive
Brokers for those chains first while it draws — through the program's market-data connection — and
falls back to Yahoo Finance (no key) when IBKR is unavailable or lists no contracts for the date;
it holds each answer for fifteen minutes, and asks only for the contracts the statement still holds;
a chain that fails costs the greeks alone. The model assumes no dividend yield and a flat 4% risk-free
rate, neither of which the statement carries, so the figures are an estimate; theta is per calendar
day and vega per one percentage point of volatility. A contract without a volatility, an underlying
price or a live expiry shows a dash under each caption and a note saying why. The greeks are in
`ui/brokers/ibkr/derive.rs` and the model in `crates/broker-core/src/option/greeks.rs`; the chains are
`host/ibkr/options.rs`.

The cockpit's pieces are `ui/brokers/ibkr/derive.rs` (the pure share groups, option legs, greeks, the
playbook's rules, coverage, moneyness, conversion and intrinsic rules), `quotes.rs` (every stock
holding, option underlying and open option contract the page asks the app's quote feed for, and the
live prices), `account.rs`, `cards.rs`, `bar.rs` (the group's thin cash bar), `expiries.rs`,
`activity.rs` and `text.rs`.

The option cards carry a playbook read from the same prices. A sold leg is marked **Close** once 80%
of its premium is captured, or once 50% is captured within the first quarter of the trade's
sale-to-expiry life; it is marked **Roll** when its absolute delta is over 0.42 with fewer than 21
days left. A close wins over a roll when both reach, and the 50%-early reason is shown when it
applies. The first quarter is measured from the statement's sale date, so a leg without one can only
meet the 80% rule. Captured premium reads the same live → chain → statement price as the card, so a
statement mark is marked stale there too. The options dashboard counts the suggestions above its
groups (`2 to close · 1 to roll`), and its sort can raise the advised legs first. The suggestions are
advisory and place no order. The thresholds are constants in `derive.rs`.

A signal sits on the card it belongs to, not in a separate list. A share card says when the statement
carries no last price for it. An option card states a contract expiring within the week, one within 2%
of its strike (either side, in the money or out of it), a sold put whose assignment the statement's
cash does not cover, and no price. The moneyness badge follows the side of the trade: a sold contract
is amber within 2% of its strike, red in the money and green out of it beyond that band, while a
bought contract reads the other way round; a contract with no underlying price at all wears a neutral
**No price** badge. An option in the money states its intrinsic value per contract in the money band,
from the app's latest quote for its underlying or, where the feed has none, the statement's own
underlying price; the figure is green for a bought contract and amber for a sold one, and a contract
out of the money has no such cell. The expiry tile's day count is green with
more than 45 days left, amber from 22 to 45 and red at 21 or fewer, an expired contract included. A
sold put's cell in the money band is its **Liability**: the cash its assignment would need (`strike ×
contracts × 100`) in amber, in the option's own currency; a sold call's states the shares it would
deliver and what covers them. The cell holds no
cash figure, percentage or shortfall of its own. The assignment is converted into the account's
currency with the statement's `fxRateToBase` when the row carries one; a USD option in a non-USD
account may fall back to the app's own rate (`nav_usd`); when neither converts it, or the statement
states no cash, the summary above leaves it out of its total rather than inventing a comparison. A
bought card keeps its cost basis, price, P&L and moneyness and has no assignment panel; a long option
assigns nothing. Neither card has a Detail button: each carries its own figures.

Above the sold option cards stands one summary for every open sold put together: the assignment cash
they need in the account's currency against the account's own cash
(`Assignment cash $15,516.00 of $24,950.00 cash · 62%`), green when the cash covers it and amber when
it is short (`· short $1,234.00`) or when a put has no rate to convert (`· 2 not converted`). It is
hidden when there is no open sold put or the statement states no cash, and it is the only place that
states the account's cash and the whole-liability percentage. The fill is the need over the cash, kept
to 0…1.

The two dashboards have their own order. The shares put a group that is 25% of the account or more
first, then one with no last price, then the rest, heaviest first. The options are risk-first by
default: each of
the sold and bought groups is ordered by itself, a contract expiring within a week first, then one in
the money, then one near its strike, then a sold put whose assignment is short, then the rest; expiry
breaks a tie. A **Risk first** / **Soonest expiry** picker at the options heading switches both groups
to the contract's own date, then the ticker, strike and right; the choice is kept with the tab and a
fresh tab starts at risk-first. A statement read more than a week ago shows the read time in amber in
the account header, and the header counts the rows no chart takes (`3 rows are not charted`). Those
rows stay folded in **Not charted** at the foot of the page.

A share card leads with the ticker and company on the left and the statement's last price on the right,
the amount above a **Last price** caption; its market value is the card's headline in the shares' own
currency, with the P&L at the statement's last price beside it in the colour of its sign and the
group's share of the portfolio on the right — **% of portfolio**, amber at 25% of the account or
more. Under them stands the supporting row: the quantity, the average cost and the total cost (the
quantity times the average cost). An option card stacks bands, each closed by a hairline. Its head
puts the ticker large with the stock's price under it, the contract as an option trader says it —
`3 × Short $15 call`, the contracts held leading the name and the strike in it — with the moneyness
badge under it, and the expiry as a tile on the right, the day across the tile's top and the days it
has left under the number. The next band is one tinted well of money: the option's own price with
the leg's P&L beside it in the colour of its sign and what it was sold at under them, the cash an
assigned put would owe (or the shares an assigned call would deliver), the break-even, and — while
the option is in the money — its intrinsic value per contract; each its own cell divided by a
hairline, and a bought leg shows its price with the P&L beside it, its cost basis and the intrinsic
as further cells. The
row under that carries what the playbook suggests. The last band is the greeks: delta, gamma and vega
per share and theta per contract, in four columns divided by hairlines, with `Implied volatility
unavailable` in place of them when the chain gives no volatility; a sold leg's delta is coloured by
its absolute value — green under 0.1, amber under 0.25, orange-red under 0.4 and red above that —
and a bought leg's reads the other way round. A price only the statement carries wears a **Stale**
badge beside it, on the option's price and on the stock. A last price the statement lacks is a dash
in the header on either card. A sold option's P&L is `(premium − last) × contracts × 100`; a bought option's is
`(last − cost) × quantity × 100`. The statement's last price is per contract, and a leg without one
shows `—` rather than a figure the statement never carried.

At the foot of the Account tab sits the raw query panel, which states what the query carried: every
section, its row count and the columns under its header, including the sections this app does not
read yet. The
report behind it is the statement as its delivery wrote it, kept beside the typed statement in the
local-only settings `ibkr.report` and `ibkr.statement`. Any section can be shown as a plain table
under the panel: its own column names and cells, exactly as the delivery wrote them, with a picker to
switch between the sections the query carried. The columns can be shown or hidden, reordered and
renamed; a chosen column the statement no longer carries is named under the table. A one-table query
that concatenates several tables is read table by table, and a Transaction Fees table that follows
Trades is kept as its own section by its tax columns. A statement written before the report existed
still reads the typed statement it was written with, and the panel waits for the next refresh; a
statement whose report is present but whose typed version is older than the reader is re-read from
that report at startup, so a reader fix (long options named by columns, each row's
`fxRateToBase`) reaches it without asking IBKR again. A start never fetches by itself: with no report
the old typed statement is left exactly as it is. The raw table takes the height its rows need, so
the page scrolls as one and every row the statement gave is there.

**Expiries** is a supporting summary of the sold options expiring within 30 days, soonest first: the
day, the symbol, the right and strike, the contracts, the moneyness, the premium and what covers the
leg. It sits on the Options tab under the cards. The day wears the same colour rule as the cards'
expiry day count, and the moneyness column keeps the sold contract's tones: amber within 2% of the strike,
either side, red in the money and green out of it beyond that band, since every row here is a contract
the account sold. It is not the options dashboard, and a statement with no option in the range draws
no section.
**Recent activity** lists the last fills on the Account tab, newest first, with a filter for shares,
options and bonds. The contracts the statement closed are not here: the Options tab lists them under
its cards, each with what the trade made. A fill's value is what the statement's
own price and quantity make of it: shares are their quantity times their price, a contract is its
contracts times its premium over the hundred shares it stands for, and a bond is its face value times
the percentage of face it was quoted at (`98.5156%`, which is no share's price). Every fill is listed
and the list is sorted by the fill's own moment: IBKR writes its Trades section grouped by ticker, in
no time order at all, so the section's order is never taken for a timeline.

At the top of the Account tab the cockpit states **what the account was worth**, from the
statement's Equity Summary in Base section: the statement's own figure in the account's currency
(`€86,127.71`), with the year
to date beside it (`YTD +12.4% (+€9,531.71)`), coloured by its sign, and `YTD —` when the summary
has no baseline. Under the figure stand the parts the summary splits the value into, in the
statement's own currency (`Cash €24,915.03 · Stock €48,205.19 · Options −€5,095.92 · Bonds
€1,230.44`), then the two days as two facts: `Statement as of Dec 2, 2026`, and — smaller and grey,
marked as an estimate — `≈ $93,327.99 · USD estimate at the Dec 2, 2026 ECB rate`. The summary
carries no rate of its own, so the dollars are the app's own conversion at the market's rate, not a
figure the account holds; the line's tooltip says the statement states EUR and this dollar figure is
an estimate at the ECB rate shown. A part the summary does not split out is left out of the line
rather than shown as none. The section lists a row per report date, so the latest day is the one
stated, and a statement carrying several accounts is read for the one its positions are held in. The
year-to-date baseline is the latest row before that year, or the first row of the year when the
summary carries none from before.

The conversion is worked out once, on the worker that reads the statement, and cached with it, so the
page waits for nothing and a rate is asked of the market once per statement. **The rate is the
statement's report date's ECB rate, or the last business day before it when that day's rate is not
published yet** — a Monday reads Friday's, a weekend reads that Friday's — and never an older cached
rate, so a Dec 7 statement can no longer use a Dec 2 rate. A cached estimate whose rate is older than
that last business day is dropped when the statement is loaded, and the next refresh works out the
right one. A rate that cannot be read, or a currency the app does not convert — the summary is in the
account's base currency, whatever it is — costs the estimate line and its rate, never the statement's
own figure, its date or the parts under it: nothing is drawn in their place, and no banner says so,
since a missing estimate is not a problem with the statement. A query that does not ask for the
section says the account's value is not in it, and never adds the positions up into a figure the
statement did not state.

| Piece | Where |
| --- | --- |
| Reading the CSV | `crates/broker-core` (`ibkr/flex.rs`, on `csv::parse_records`). Header-driven: every column is found by name in both spellings IBKR writes (`Cost Basis Price` and `costBasisPrice`), and a row that cannot be charted keeps its reason. Both shapes of the file read the same: several sections led by their name with `Header`/`Data` markers, and the one-section file whose first row is the column names. `parse_report` keeps every section, column and row in a `Report`; `parse` is the typed projection of it, and `positions_from_report` runs the current reader over a kept report without a fetch. A bought option's row may carry its contract in the OCC symbol (`GRAB  271217C00004500`) or in `UnderlyingSymbol`, `Strike`, `Expiry` and `Put/Call` columns: the columns are read into the OCC symbol `option::occ_symbol` writes, and the delivery's description is kept. |
| The statement's types | `degenview_broker_core`: `statement` (the share positions, the bought options, the fills, the rows not charted and why; a position, a bought option or a short option also keeps the statement's `fxRateToBase`) and `option` (a short option's strike, expiry, premium, last price and conversion rate, what a closed one was bought back for, and so what it made). The words are the app's — `model/statement.rs` says what a reason reads as — and the statement is stored as it comes back from the crate. |
| The account's value | `statement::Nav` holds the figure, the account's currency, what it splits into and the report date; `ibkr/flex.rs` keeps the latest day of the **Equity Summary in Base** section — or of `NAV in Base` / `NetAssetValue in Base` — for the account the positions are held in, and a row without a total is no figure at all. `statement::YearToDate` holds the summary's baseline and latest rows (the latest row before the year, or the first row of the year), or is absent with one row. `host/ibkr/mod.rs` converts the latest figure to dollars with the app's own `FxRateService` on the worker and caches both with the statement (`nav_usd`), so a restart draws both figures without a fetch. The conversion is the strict one (`FxRateService::strict_conversion`): the report date's rate or the last business day before it, never the portfolio's week-wide fallback; a cached `nav_usd` older than that last business day is dropped at load. `ui/brokers/ibkr/account.rs` draws them and computes the year-to-date percent and sum. |
| The fetch | `host/ibkr/mod.rs`: the query id (the local-only setting `ibkr.flexQueryId`, entered in Settings ▸ Brokers), the token (the operating system's secret store, entered there too) and the statement last read (the local-only settings `ibkr.statement` and `ibkr.report`, the second the statement as its delivery wrote it), so a restart shows what the account held without asking IBKR again while the token is still saved. Returning to the tab or to its window asks again through the same `refresh`, at most once every five minutes from the last attempt (`IbkrSnapshot::auto_refresh_due`; the hook is in `ui/brokers/mod.rs` and `app/tabs.rs`, never the card drawing). `CachedStatement.version` names the typed reader that wrote it; a statement older than `STATEMENT_VERSION` is re-read from the kept report at startup (read time and dollars kept), and one with no report is left untouched rather than fetched. Never iCloud. |
| What a chart draws | `workspace/ibkr.rs` hands each market chart the cost basis of its holding, the fills of it and the options sold of it, gathered once per statement; `ui/chart/card/cost_basis.rs` draws the level, `ui/chart/card/ibkr_trades.rs` the arrows, `ui/chart/card/sold_options.rs` the option bands. Each kind is an eye-only row in the Object tree (**Cost basis**, **Trades**, **Options sold**) while the chart has data for it: hiding one keeps the statement's data, is per chart, and is saved with the layout. A chart shows all three until the user hides one. |

A **Trades** section is read at either level of detail. At `EXECUTION` level each row is a fill: the
price (`TradePrice`), the side (`Buy/Sell`) and the moment (`DateTime`, `yyyyMMdd;HHmmss` in New York
time, read with the offset in force that day). At `CLOSED_LOT` level a row names the lot a sale
closed, and its price and moment are that lot's **entry**, so it is read as the buy or the sell that
opened it rather than the exit. A lot's `CostBasis` is never used as a fill price.

A fill is an arrow that names it, `[100 x 187.40] --->` — the shares first, then the price: its head stands on the bar of the
moment, a buy under the price and a sell over it, pointing right either way and coloured with the
chart's up or down. On a bar shorter than a day the head sits at the fill's point inside the bar; a
fill before the open or after the close goes at the edge of the session's first or last bar, since
those hours are not drawn; on a daily or longer bar it goes at the middle. The price stands before
the arrow, or after its head where another price holds that place already, and is left out only
where neither side has room — at the plot's edges — so the arrow then marks the fill alone. A fill
of a currency is counted and named under the table rather than drawn — a bond's is not: Recent
activity lists it under its Bonds filter, as its price is a percentage of its face value — and a fill of a day
the chart has no bar of — data that lags it, or a replay that has not reached it — is not drawn at
all.

An **option the account has sold** is drawn on its underlying's chart instead of being counted. The
row is the `OPT` one whose quantity is negative, and its contract is read from the symbol
(`AAPL  260116C00200000`: the ticker, the expiry, the right and the strike in thousandths, the tail a
fixed width so a padded ticker and an unpadded one both read) or, where the query asks for the fields
instead, from `Strike`, `Put/Call`, `Expiry` and `UnderlyingSymbol`. On the chart: the strike as a
hairline, a band from the strike to where the trade breaks even — the premium on top of a call's
strike, under a put's — from the bar it was sold on to the close of the day it expires, that day's
hairline, and a dot at the price the shares stood at when it was sold, joined to its strike twice
over: a dashed hairline drops straight from the dot to the level at the bar it was sold on — how far
the trade's level lay from the shares that day — and a second, bent one runs out to the strike where
the band ends, since the premium is given back slowly at first and quickly as the day comes. A call's
band is drawn in the chart's up green and a put's in its down red, which is what tells the two apart
where they cross, and the label names the contract as it is sold: `3 × 265 Call · 6.50`. The day the
band ends is read beside that end — the option's expiry while it runs, in the language in use, and
held at the plot's edge when the option expires past it. An option whose day is past the chart's
newest bar ends where that day will stand, counted along the market's sessions, so the band stops at
the option's own expiry rather than running on to the plot's edge. The premium is the statement's
cost basis of the short, fees included, and the sale
is the fill that opened the short the account holds now — the last sale after the last time the
statement shows it flat, so a contract sold twice is marked at the sale that opened the second trade:
a statement without a Trades section draws the strike, the band and the expiry, and no sale.

Panning or zooming away from a trade's ends does not reshape it. The dot and the words beside it are
drawn only where the plot holds them; the two joins from the dot are drawn wherever they cross the
plot, so a trade sold left of the plot still drops its hairline to the level and still reaches the
strike where its band ends, and a band sold left of the plot holds the plot's own left edge. The end
of a band stays the trade's own — the day the option expires, or the day it was closed — even when a
pan carries that day off the right of the plot: the fill, the level and the curve are laid out to it
and the plot clips them, so the curve keeps its shape, leaving the plot on its way to the strike
instead of being bent to meet the plot's edge.

Nor does leaving the plot's height cost a trade its picture. The strike's own hairline, the band's
fill and its label are the plot's to cut: a zoom that carries the strike above or below the plot
draws none of them where the plot is not, while the dot, the hairline dropping from it and the curve
stay — laid out to the strike where it stands, they leave the plot through its edge, so a call
struck far above the shares still shows the curve climbing out of the top of the plot towards it.

An option the account has **closed** — bought back, or left to expire — is drawn too, faint, and its
band stops at the close of the day the trade did rather than the day the contract would have expired
on: the shares after that owe the contract nothing. No hairline runs down the plot there: the expiry
hairline marks a date the shares still have to meet, and the day a trade was bought back is only where
it stopped. The positions list holds only what is still open,
so these are rebuilt from the fills: `closed_options` in `option/mod.rs` walks each contract's fills
in order and splits them into trades (`short_trades`) — a sale while the account is flat opens one, a
sale while a short stands adds to it, and the buy that leaves it flat ends it — so a contract sold,
bought back and sold again is two trades of one contract each, never one band of two. A trade still
short with a fill of the account's own position left is the positions row's, not a second band; one
still standing past its expiry is closed at that day's open. Both prices come from the trade's own
fills — what its contracts were sold for, and what was paid a share to buy them back, a contract that
lapsed standing at nothing — since a closed trade has no cost basis of its own to read. What the
trade made is that difference over the shares its contracts stand for (a hundred a contract), and
that is what the closed label ends on: `3 × 265 Call · 6.50 → 2.10 · +$1,320.00`. The day beside its
band's end is the day the trade was closed, or the day it expired where it ran into its expiry; a
trade bought back for more than it was sold for reads its loss the same way. Commissions are not in
it: the two prices are the statement's
`T. Price` of each fill, so the figure is the premium kept, not the broker's realized P/L.

A label slides along its row to clear one already drawn there, and is left out only where neither
side of its level has room at all; the levels it names are not. The day at the band's end is placed
first, so the end keeps its date even where a long closed label fills the row. An option held long
draws no band: it is a Bought options card on the Broker page. An option whose expiry and strike the
statement leaves out is listed with the rows that have no chart.

Not done: nothing is written to IBKR, its orders are not read and the playbook places no order. The
page is not a live copy of the account: a statement is as fresh as the last refresh, and the page says
how old it is. Live quotes lead every market price, then the option chain, and the statement's mark is
the last resort, marked stale. The account value, cash, year to date, cost basis, break-even, premium
and assignment remain the statement's.

## Trying it without an account

The broker crate ships a mock exchange (the stateful fake its own tests use, built from the
exchange's published specification). To drive the whole flow in a real window with no account and no
money:

```bash
cd ../degenview-brokers && cargo run --example mock_exchange --features testing
```

It prints a throwaway key and the two addresses. Then start the app with those and the
`dev-mock-broker` feature (never enable it for a distributed build: it compiles the mock in and reads
the variables; the crate honours loopback addresses only, so a stray variable cannot redirect a signed
request):

```bash
DEGENVIEW_MOCK_BROKER_URL=http://127.0.0.1:<port> DEGENVIEW_MOCK_BROKER_WS_URL=ws://127.0.0.1:<port> \
  DEGENVIEW_NO_KEYCHAIN=1 cargo run --release --features dev-mock-broker
```

and paste the printed key in Settings ▸ Brokers. Place, edit and cancel orders from the panel and the
chart; the mock keeps its own state, so nothing leaves the machine.

## Verification

Automated (all against the mock; none can place a real order): the crate's tests (including its
conformance suite and the two-account tests), and the app's tests of the host, the screens (confirm-then-send, edit, cancel,
drag, Escape, the ✕), the workspace and the menu. Pictures for review are written by
`DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib gallery_of_live_trading -- --ignored` (and
`gallery_of_chart_trading`, and `gallery_of_sold_options` for the bands in both themes). Not done:
the screens have not been driven in a real macOS window, and nothing has run against a real Coinbase
account. Both are needed before this ships; see the pull request descriptions for the checklist.

## Not done yet / not verified

* **The venue layer is the path for the panel and the chart.** What the screens *ask* a broker goes
  through `BrokerCommands` (`trading/broker/commands.rs`: retry, cancel, paged history and fills, and
  the edit: the crate's `edit_session::EditSession`, worded by `trading/edit/`); what they *read* goes through `TradingBackend`; a test
  fails if `ui/` or `workspace/` name a broker's runtime or the host (Settings ▸ Brokers excepted).
  Still on `BrokerHost`: Settings ▸ Brokers (it manages connections). The user's choices are
  `TradingHub::prefs`. The hub is handed to each window (`WindowEnv`), not read from a global.
  `trading/` does not import `ui` (a test checks). The findings, evidence and proposed fixes are in
  [reviews/broker-architecture-follow-ups.md](reviews/broker-architecture-follow-ups.md).

* **Binance spot** (the crate's `binance` feature) has never run against a real account either: its
  mock is built from Binance's documentation, and the crate's `docs/binance.md` lists what is inferred.
  It has no in-place edit (`can_edit` is false for its orders, so only cancel is offered), no paged history, and
  shows fees paid in BNB as 0. Its settings words (`ui/settings/broker_words.rs`) are translated here
  like Coinbase's.
* **Kraken spot** (the crate's `kraken` feature) is marked **experimental**: the descriptor's
  `experimental` flag puts an "Experimental" chip on its card in Settings ▸ Brokers and says so in
  the connect list. Nothing that needs a key has run against Kraken; the mock is built from its
  documentation and the recorded traffic of other clients. The crate's `docs/kraken.md` lists what
  is verified and what is inferred. The flag goes in the crate once a read-only key has been run
  through it. Its settings words are translated in `ui/settings/broker_words.rs` like the others.
* **OKX spot** (the crate's `okx` feature) is experimental like Kraken: same chip, same wording. The
  key has three secrets (API key, secret key and a passphrase the user chose), so its card has three
  fields. Only the global `www.okx.com` works; accounts registered in the US or the EEA live on other
  servers and are not supported (the setup steps say so). OKX has no test-order endpoint, so the
  order preview is an estimate. Nothing that needs a key has run against OKX; the crate's
  `docs/okx.md` lists what is verified and what is inferred. Its demo trading mode (a header and a
  `wspap` host) is not offered. Its settings words are translated in `ui/settings/broker_words.rs`.
* **Bitvavo** (the crate's `bitvavo` feature; euro and USDC spot markets such as `BTC-EUR`) is
  experimental like Kraken: same chip, same wording. A key is an API key and its secret; the setup
  steps ask for View and Trade and say to leave **Withdraw digital assets** off, because Bitvavo's
  API withdrawals need no second factor. Nothing that needs a key has run against Bitvavo (it has no
  sandbox for REST; its UAT environment is for FIX clients and needs credentials from Bitvavo); the
  crate's `docs/bitvavo.md` lists what is verified (only keyless calls) and what is inferred. Bitvavo
  needs an `operatorId` on every order request: the crate sends the constant `1`, so these orders
  look the same as the account's own. Orders, history and fills are listed per market, so a full
  list reads at most the eight markets seen with the account (recent orders and holdings), and a
  finished order placed elsewhere is found by its id only when the market is known. Changing an
  order is Bitvavo's own in-place update. Its words are translated in
  `ui/settings/broker_words.rs`.
* **Alpaca** (the crate's `alpaca` feature) is two venues on one adapter: **Alpaca** (US stocks and ETFs, real
  money) and **Alpaca Paper** (the same account type with simulated money, `real_money: false`, so it
  wears the `TEST` pill and is the way to try the adapter with a free key). Both are experimental
  like Kraken. A key is a key ID and a secret; Alpaca's keys **cannot be limited to reading**, which
  the setup steps and the permission note say plainly. Orders last the day (`TimeInForce::Day`) or
  until cancelled; a fractional order, or one sized in dollars, is day only. Changing an order is
  Alpaca's replace: the order gets a new id and the old one ends as "replaced" (no cancelled notice).
  The balances are the account's cash and its long positions (shorts are not shown or traded);
  Alpaca has no preview endpoint, so the preview is an estimate that also says when the market is
  shut and when buying power is short. Prices come from the IEX feed on a free account. The crate's
  `docs/alpaca.md` lists what is verified (only keyless refusals) and what is inferred. Its words
  are translated in `ui/settings/broker_words.rs`. Sign-in with Alpaca (OAuth) is for market data
  only and does not trade.
* **Bitpanda Fusion** (the crate's `bitpanda` feature; the `bitpanda` source's markets such as
  `BTC-EUR`) is experimental: same chip, same wording. One Fusion API key (Read, and Trade to
  trade; never Transfer), separate from the market-data key of Settings ▸ Market Data ▸ Bitpanda. Fusion keeps no
  client order id, so a lost order is looked for by its terms (`Connection::find_pending`); two
  identical orders sent within two minutes, one from elsewhere, cannot be told apart. Market, limit
  and stop-limit orders, good til cancelled; no edit; the preview is an estimate from the order
  book and the account's fee tier; no account stream (orders are polled every 5 seconds); no
  sandbox. Nothing that needs a key has run against Bitpanda; the crate's `docs/bitpanda.md` lists
  what is inferred. Its words are translated in `ui/settings/broker_words.rs`.
* **Bybit** (the crate's `bybit` feature; the `bybit` source's spot markets such as `BTCUSDT`, never
  its perpetuals) is experimental: same chip, same wording. A key is an API key and its secret
  (System-generated HMAC; Read-Only, or Read-Write with Spot Trade; never Withdrawal or a transfer
  permission). Only the global `api.bybit.com` works: the accounts of Bybit's regional sites live on
  other servers, and the setup steps say so. Limit orders (good til cancelled, immediate or cancel,
  fill or kill, post only) on every account; market orders only on a unified account (classic
  accounts get limit orders only). Changing an order is Bybit's own in-place amend. Bybit has no
  order-test endpoint, so the preview is an estimate from the book, the market's rules and the fee
  rate. Finished orders and fills are read for the newest 7 days only; a fee paid in a third coin
  shows as 0. Nothing that needs a key has run against Bybit; the crate's `docs/bybit.md` lists what
  is verified (only the public market endpoints) and what is inferred. Its words are translated in
  `ui/settings/broker_words.rs`. The first run with a real key should be Read-Only.
* **BingX** (the crate's `bingx` feature; the `bingx` source's spot markets such as `BTCUSDT`, never
  its perpetuals) is experimental: same chip, same wording. A key is an API key and its secret. BingX
  makes a new key read-only; spot trading is switched on to place orders, and futures, withdrawals
  and universal or internal transfers stay off. Limit orders (good til cancelled, immediate or cancel,
  fill or kill, post only); a market
  buy is sized in the quote asset (a buy by quantity is refused before sending) and a market sell by
  quantity. There is no stop-limit and no change in place (cancel and place again), and BingX has no
  order-test endpoint, so the preview is an estimate. Client ids go out with underscores where the
  app's have dashes and come back as dashes. An unfiltered fills read covers at most 8 known markets
  and has no cursor. BingX blocks an endpoint for a fixed 300 seconds when a rate limit is passed, so
  the connection keeps well under it (a gap of 250 ms). Nothing that needs a key has run against
  BingX; the crate's `docs/bingx.md` lists what is verified (only the public market endpoints) and
  what is inferred, and its specification is BingX's own `api-ai-skills` repository, because the
  documentation site is a script-rendered page. Its words are translated in
  `ui/settings/broker_words.rs`. The first run with a real key should be read-only.
* **Bitget** (the crate's `bitget` feature; the `bitget` source's spot markets such as `BTCUSDT`, never
  its perpetuals) is experimental: same chip, same wording. A key is an API key, its secret and a
  passphrase the user chose. Only a **Unified Trading Account** works (Bitget's v3 API); a Classic
  account is refused with a message to upgrade it. Limit orders (good til cancelled, immediate or
  cancel, fill or kill, post only); a market buy is sized in the quote asset and a market sell by
  quantity. There is no stop-limit; changing an order is Bitget's in-place modify. The preview is an
  estimate. Finished orders and fills go back 90 days. Nothing that needs a key has run against
  Bitget; the crate's `docs/bitget.md` lists what is verified (only keyless calls) and what is
  inferred. Its words are translated in `ui/settings/broker_words.rs`. The first run with a real key
  should be read-only. **Bitget Demo** is the same adapter on Bitget's demo trading with a Demo API
  key: `real_money: false`, so it wears the `TEST` pill and is the way to try the adapter.
* **Robinhood** (the crate's `robinhood` feature; US dollar crypto markets such as `BTC-USD`, the
  `robinhood` source's charts) is experimental: same chip, same wording. A key is the API key
  Robinhood shows and the private half of an Ed25519 pair the user generates, plus which order action
  was enabled (with fee tiers or without). There is no stream (the runtime's refreshes do the
  following), no edit, and the preview is an estimate from Robinhood's `estimated_price`, not an
  exchange preview. Without fee tiers the ticket offers good til cancelled only: it has one list of times in
  force, and Robinhood's limit order there takes none. Nothing that needs a key has run against Robinhood; the crate's
  `docs/robinhood.md` lists what is verified and what is inferred. Its words are translated in
  `ui/settings/broker_words.rs`. Its card also wears a **US only** chip (`Descriptor::us_only`):
  Robinhood offers the API to US customers; its charts work anywhere the public endpoints answer.
* Two Coinbase portfolios have not been tried together against the real service. The account id is
  the key's `portfolio_uuid`; a key without one is the account `default`, which two such keys would
  share. The two-account behaviour is tested against two fake exchanges sharing one journal.
* A key the operating system would not let go of (a failed Keychain, Credential Manager or Secret
  Service removal) is reported, not worked around; the real failures could not be provoked here.
* The AI-key, snapshot-secret and webhook stores still remove their secrets best-effort.
* Nothing here has been run against a real account by the author of the change. The mock
  exchange is built from Coinbase's published specification; see the crate's `docs/coinbase.md` for
  what could not be verified.
* The ticket offers good-til-cancelled and fill-or-kill, not good-til-date (it needs a date picker).
  Brackets, TWAP and scaled orders are not implemented.
* A chart's lines show the working orders of *its* market only; a position-style summary does not
  exist (spot balances are not positions).
* Figures use `.` for decimals and `,` for thousands whatever the system locale; typed numbers accept
  `.` or `,` as the decimal separator but never a thousands separator.
* The shared widgets of the paper ticket were not extracted: the live ticket builds from `kit`
  controls, so paper trading is untouched. The one shared change is the pill's hit testing in
  `paper_chart_trading::marker`, which now also reads a click on the ✕ that lands on the pill's body.
