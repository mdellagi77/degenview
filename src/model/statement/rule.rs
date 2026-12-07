//! The rules that turn a statement into the marks a chart draws.
//!
//! A rule has a stable id and a kind; the built-ins are the cost basis, the fills and the sold
//! options. The set is evaluated once per statement, by market, and the chart receives the marks;
//! which of them it draws is the chart's own choice (its hidden rules). The statements themselves
//! stay in `degenview-broker-core`: nothing here reads a broker.

use super::mark::{StatementBand, StatementMark, StatementSide};
use degenview_broker_core::{ParsedPositions, TradeSide, market_key};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// One built-in rule, by the id a layout stores.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub enum RuleId {
    #[serde(rename = "builtin.cost_basis")]
    CostBasis,
    #[serde(rename = "builtin.fills")]
    Fills,
    #[serde(rename = "builtin.sold_options")]
    SoldOptions,
}

impl RuleId {
    /// Every built-in rule, in the order a chart lists them.
    pub const ALL: [Self; 3] = [Self::CostBasis, Self::Fills, Self::SoldOptions];
}

/// What a rule reads from a statement, and what it makes of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuleKind {
    /// The level at what a share of the market cost the account.
    CostBasis,
    /// One point at each fill of the market.
    Fills,
    /// One band at each option the account sold against the market.
    SoldOptions,
}

/// One rule: its stable id and what it draws.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub id: RuleId,
    pub kind: RuleKind,
}

/// The rules that produce a chart's statement marks.
#[derive(Clone, Debug, PartialEq)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            rules: RuleId::ALL
                .into_iter()
                .map(|id| Rule {
                    id,
                    kind: match id {
                        RuleId::CostBasis => RuleKind::CostBasis,
                        RuleId::Fills => RuleKind::Fills,
                        RuleId::SoldOptions => RuleKind::SoldOptions,
                    },
                })
                .collect(),
        }
    }
}

impl RuleSet {
    /// The marks the rules put on a chart of `symbol`.
    pub fn evaluate(&self, report: &ParsedPositions, symbol: &str) -> Vec<StatementMark> {
        self.evaluate_key(report, &market_key(symbol))
    }

    /// The marks every market in the statement gets, by [`market_key`]. A market no rule reads is
    /// left out, so a chart looks it up and gets nothing.
    pub fn by_market(&self, report: &ParsedPositions) -> HashMap<String, Vec<StatementMark>> {
        let mut markets = BTreeSet::new();
        markets.extend(report.positions.iter().map(|row| market_key(&row.symbol)));
        markets.extend(report.trades.iter().map(|row| market_key(&row.symbol)));
        markets.extend(report.options.iter().map(|option| option.market()));
        markets
            .into_iter()
            .filter_map(|market| {
                let marks = self.evaluate(report, &market);
                (!marks.is_empty()).then_some((market, marks))
            })
            .collect()
    }

    /// The marks one market gets. `key` is a [`market_key`].
    fn evaluate_key(&self, report: &ParsedPositions, key: &str) -> Vec<StatementMark> {
        let mut marks = Vec::new();
        for rule in &self.rules {
            match rule.kind {
                RuleKind::CostBasis => {
                    if let Some(position) = report
                        .positions
                        .iter()
                        .find(|position| market_key(&position.symbol) == key)
                    {
                        marks.push(StatementMark::Level {
                            price: position.cost_basis_price,
                        });
                    }
                }
                RuleKind::Fills => {
                    marks.extend(
                        report
                            .trades
                            .iter()
                            .filter(|trade| market_key(&trade.symbol) == key)
                            .map(|trade| StatementMark::Point {
                                at_ms: trade.at_ms,
                                price: trade.price,
                                quantity: trade.quantity,
                                side: match trade.side {
                                    TradeSide::Buy => StatementSide::Buy,
                                    TradeSide::Sell => StatementSide::Sell,
                                },
                            }),
                    );
                }
                RuleKind::SoldOptions => {
                    marks.extend(
                        report
                            .options
                            .iter()
                            .filter(|option| option.market() == key)
                            .map(|option| StatementMark::Band(StatementBand::from(option))),
                    );
                }
            }
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::{AssetCategory, OptionRight, Position, SoldOption, Trade};

    fn report() -> ParsedPositions {
        ParsedPositions {
            positions: vec![Position {
                account: "U1234567".into(),
                conid: None,
                symbol: "AAPL".into(),
                description: "Apple Inc".into(),
                category: AssetCategory::Stock,
                listing_exchange: "NASDAQ".into(),
                currency: "USD".into(),
                quantity: 10.0,
                cost_basis_price: 187.4,
                cost_basis_money: None,
                mark_price: None,
                position_value: None,
                report_date: None,
            }],
            trades: vec![Trade {
                account: "U1234567".into(),
                conid: None,
                symbol: "AAPL".into(),
                category: AssetCategory::Stock,
                currency: "USD".into(),
                side: TradeSide::Buy,
                quantity: 10.0,
                price: 187.4,
                at_ms: 1_700_000_000_000,
            }],
            options: vec![SoldOption {
                underlying: "AAPL".into(),
                symbol: "AAPL  270219C00210000".into(),
                conid: None,
                right: OptionRight::Call,
                strike: 210.0,
                expiry_ms: 1_800_000_000_000,
                contracts: 1.0,
                premium: 4.5,
                currency: "USD".into(),
                sold_at_ms: None,
                closed_at_ms: None,
                bought_back: None,
            }],
            ..ParsedPositions::default()
        }
    }

    #[test]
    fn a_market_gets_its_level_its_fills_and_its_bands() {
        let marks = RuleSet::default().evaluate(&report(), "aapl");
        assert!(matches!(marks[0], StatementMark::Level { price } if price == 187.4));
        assert!(matches!(marks[1], StatementMark::Point { price, .. } if price == 187.4));
        assert!(matches!(&marks[2], StatementMark::Band(band) if band.strike == 210.0));
        assert_eq!(marks.len(), 3);
        assert!(RuleSet::default().evaluate(&report(), "MSFT").is_empty());
    }

    #[test]
    fn the_statement_is_grouped_by_market_once() {
        let by_market = RuleSet::default().by_market(&report());
        assert_eq!(by_market.len(), 1);
        assert_eq!(by_market["AAPL"].len(), 3);
    }

    #[test]
    fn a_rule_id_round_trips_as_its_key() {
        let json = serde_json::to_value(RuleId::SoldOptions).unwrap();
        assert_eq!(json, serde_json::json!("builtin.sold_options"));
        let back: RuleId = serde_json::from_value(json).unwrap();
        assert_eq!(back, RuleId::SoldOptions);
    }
}
