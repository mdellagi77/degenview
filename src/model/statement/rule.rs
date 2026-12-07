//! The rules that turn a statement into the marks a chart draws.
//!
//! A rule has a stable id, an optional name and a kind; the built-ins are the cost basis, the fills
//! and the sold options, and a Level rule is the first kind a person can add. The set is saved with
//! the source (`ibkr.rules`) and evaluated once per statement, by market; the chart receives the
//! marks and hides the rules it does not draw.

use super::mark::{MarkStyle, PointShape, PointStyle, StatementBand, StatementMark, StatementSide};
use crate::i18n::tr;
use degenview_broker_core::ibkr::flex::parse_instant;
use degenview_broker_core::{ParsedPositions, Report, Section, TradeSide, market_key};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

/// One rule, by the id a layout and this source store.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RuleId {
    CostBasis,
    Fills,
    SoldOptions,
    /// A rule the user added, by its number in `ibkr.rules`.
    Custom(u64),
}

impl RuleId {
    /// The three rules the app ships, in the order a chart lists them.
    pub const BUILT_IN: [Self; 3] = [Self::CostBasis, Self::Fills, Self::SoldOptions];

    /// Whether this is one of the app's own rules, which are never edited or removed.
    pub fn is_built_in(self) -> bool {
        !matches!(self, Self::Custom(_))
    }

    /// The id as it is written in `hidden_rules` and `ibkr.rules`.
    pub fn key(self) -> String {
        match self {
            Self::CostBasis => "builtin.cost_basis".to_owned(),
            Self::Fills => "builtin.fills".to_owned(),
            Self::SoldOptions => "builtin.sold_options".to_owned(),
            Self::Custom(number) => format!("custom.{number}"),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "builtin.cost_basis" => Some(Self::CostBasis),
            "builtin.fills" => Some(Self::Fills),
            "builtin.sold_options" => Some(Self::SoldOptions),
            other => other
                .strip_prefix("custom.")
                .and_then(|number| number.parse().ok())
                .map(Self::Custom),
        }
    }
}

impl Serialize for RuleId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.key())
    }
}

impl<'de> Deserialize<'de> for RuleId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown rule id {text:?}")))
    }
}

/// What a rule reads from a statement, and what it makes of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RuleKind {
    /// The level at what a share of the market cost the account.
    CostBasis,
    /// One point at each fill of the market.
    Fills,
    /// One band at each option the account sold against the market.
    SoldOptions,
    /// A level read from one column of a report section.
    Level(LevelRule),
    /// A point read from a moment and a value column of a report section.
    Point(PointRule),
    /// A line through the moments and values of a report section.
    Series(SeriesRule),
    /// A shaded band between two moments and two values of a report section.
    Band(BandRule),
}

/// One point a person adds: a section, the row that names the market, the moment and value it marks,
/// an optional row filter and the shape of the mark.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointRule {
    pub section: String,
    pub symbol_column: String,
    pub time_column: String,
    pub value_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CellFilter>,
    #[serde(default)]
    pub shape: PointShape,
}

/// A line through the moments and values of one report section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeriesRule {
    pub section: String,
    pub symbol_column: String,
    pub time_column: String,
    pub value_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CellFilter>,
    #[serde(default)]
    pub style: MarkStyle,
}

/// A shaded band between two moments and two values of one report section.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BandRule {
    pub section: String,
    pub symbol_column: String,
    pub start_column: String,
    pub end_column: String,
    pub low_column: String,
    pub high_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CellFilter>,
    #[serde(default)]
    pub style: MarkStyle,
}

/// One level a person adds: a section, the row that names the market, the value it draws at, an
/// optional row filter and the colour of its line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelRule {
    pub section: String,
    pub symbol_column: String,
    pub value_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<CellFilter>,
    #[serde(default)]
    pub style: MarkStyle,
}

/// A row is read only when this column holds this text, compared without case.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CellFilter {
    pub column: String,
    pub value: String,
}

/// One rule: its stable id, the name a person gave a custom rule, and what it draws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: RuleId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub kind: RuleKind,
}

impl Rule {
    fn built_in(id: RuleId) -> Self {
        Self {
            id,
            name: String::new(),
            kind: match id {
                RuleId::CostBasis => RuleKind::CostBasis,
                RuleId::Fills => RuleKind::Fills,
                RuleId::SoldOptions => RuleKind::SoldOptions,
                RuleId::Custom(_) => RuleKind::CostBasis,
            },
        }
    }

    /// The section and symbol column this rule reads, when it reads the report.
    fn report_source(&self) -> Option<(&str, &str)> {
        match &self.kind {
            RuleKind::Level(level) => Some((&level.section, &level.symbol_column)),
            RuleKind::Point(point) => Some((&point.section, &point.symbol_column)),
            RuleKind::Series(series) => Some((&series.section, &series.symbol_column)),
            RuleKind::Band(band) => Some((&band.section, &band.symbol_column)),
            _ => None,
        }
    }
}

/// The rules that produce a chart's statement marks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl Default for RuleSet {
    fn default() -> Self {
        Self {
            rules: RuleId::BUILT_IN.into_iter().map(Rule::built_in).collect(),
        }
    }
}

impl RuleSet {
    /// The built-ins first, then the rules a person added, each in the order they were added.
    /// A stored set that lost a built-in (an older build, or an edit) gets it back.
    pub fn normalized(self) -> Self {
        let mut rules: Vec<Rule> = RuleId::BUILT_IN
            .into_iter()
            .map(|id| {
                self.rules
                    .iter()
                    .find(|rule| rule.id == id)
                    .cloned()
                    .unwrap_or_else(|| Rule::built_in(id))
            })
            .collect();
        rules.extend(self.rules.into_iter().filter(|rule| !rule.id.is_built_in()));
        Self { rules }
    }

    /// The rules in the order a chart lists them.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// The rule `id`, when the set has it.
    pub fn rule(&self, id: RuleId) -> Option<&Rule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    /// What a row in the Object tree calls the rule: the built-in's translated name, or the name
    /// a person gave their own.
    pub fn label(&self, id: RuleId) -> String {
        match id {
            RuleId::CostBasis => tr!("Cost basis").to_owned(),
            RuleId::Fills => tr!("Trades").to_owned(),
            RuleId::SoldOptions => tr!("Options sold").to_owned(),
            RuleId::Custom(_) => self
                .rule(id)
                .map(|rule| rule.name.clone())
                .unwrap_or_default(),
        }
    }

    /// Adds a Level rule and returns its new id.
    pub fn add_level(&mut self, name: String, level: LevelRule) -> RuleId {
        self.add(name, RuleKind::Level(level))
    }

    /// Adds a Point rule and returns its new id.
    pub fn add_point(&mut self, name: String, point: PointRule) -> RuleId {
        self.add(name, RuleKind::Point(point))
    }

    /// Adds a Series rule and returns its new id.
    pub fn add_series(&mut self, name: String, series: SeriesRule) -> RuleId {
        self.add(name, RuleKind::Series(series))
    }

    /// Adds a Band rule and returns its new id.
    pub fn add_band(&mut self, name: String, band: BandRule) -> RuleId {
        self.add(name, RuleKind::Band(band))
    }

    fn add(&mut self, name: String, kind: RuleKind) -> RuleId {
        let id = RuleId::Custom(
            self.rules
                .iter()
                .filter_map(|rule| match rule.id {
                    RuleId::Custom(number) => Some(number),
                    _ => None,
                })
                .max()
                .unwrap_or(0)
                + 1,
        );
        self.rules.push(Rule { id, name, kind });
        id
    }

    /// Renames and rewrites a custom rule. A built-in is the app's own and is left alone.
    pub fn replace(&mut self, id: RuleId, name: String, kind: RuleKind) {
        if id.is_built_in() {
            return;
        }
        if let Some(rule) = self.rules.iter_mut().find(|rule| rule.id == id) {
            rule.name = name;
            rule.kind = kind;
        }
    }

    /// Removes a custom rule. Returns whether it was there.
    pub fn remove(&mut self, id: RuleId) -> bool {
        if id.is_built_in() {
            return false;
        }
        let before = self.rules.len();
        self.rules.retain(|rule| rule.id != id);
        self.rules.len() != before
    }

    /// The marks the rules put on a chart of `symbol`.
    pub fn evaluate(
        &self,
        report: Option<&Report>,
        typed: &ParsedPositions,
        symbol: &str,
    ) -> Vec<StatementMark> {
        self.evaluate_key(report, typed, &market_key(symbol))
    }

    /// The marks every market in the statement gets, by [`market_key`]. A market no rule reads is
    /// left out, so a chart looks it up and gets nothing.
    pub fn by_market(
        &self,
        report: Option<&Report>,
        typed: &ParsedPositions,
    ) -> HashMap<String, Vec<StatementMark>> {
        let mut markets = BTreeSet::new();
        markets.extend(typed.positions.iter().map(|row| market_key(&row.symbol)));
        markets.extend(typed.trades.iter().map(|row| market_key(&row.symbol)));
        markets.extend(typed.options.iter().map(|option| option.market()));
        if let Some(report) = report {
            for (name, symbol_column) in self.rules.iter().filter_map(Rule::report_source) {
                let Some(section) = report.section(name) else {
                    continue;
                };
                for row in 0..section.rows.len() {
                    let symbol = section.text(row, symbol_column);
                    if !symbol.trim().is_empty() {
                        markets.insert(market_key(symbol));
                    }
                }
            }
        }
        markets
            .into_iter()
            .filter_map(|market| {
                let marks = self.evaluate(report, typed, &market);
                (!marks.is_empty()).then_some((market, marks))
            })
            .collect()
    }

    /// The marks one market gets. `key` is a [`market_key`].
    fn evaluate_key(
        &self,
        report: Option<&Report>,
        typed: &ParsedPositions,
        key: &str,
    ) -> Vec<StatementMark> {
        let mut marks = Vec::new();
        for rule in &self.rules {
            match &rule.kind {
                RuleKind::CostBasis => {
                    if let Some(position) = typed
                        .positions
                        .iter()
                        .find(|position| market_key(&position.symbol) == key)
                    {
                        marks.push(StatementMark::Level {
                            rule: rule.id,
                            price: position.cost_basis_price,
                            label: None,
                            style: MarkStyle::Accent,
                        });
                    }
                }
                RuleKind::Fills => {
                    marks.extend(
                        typed
                            .trades
                            .iter()
                            .filter(|trade| market_key(&trade.symbol) == key)
                            .map(|trade| StatementMark::Point {
                                rule: rule.id,
                                at_ms: trade.at_ms,
                                price: trade.price,
                                label: None,
                                style: PointStyle::Fill {
                                    quantity: trade.quantity,
                                    side: match trade.side {
                                        TradeSide::Buy => StatementSide::Buy,
                                        TradeSide::Sell => StatementSide::Sell,
                                    },
                                },
                            }),
                    );
                }
                RuleKind::SoldOptions => {
                    marks.extend(
                        typed
                            .options
                            .iter()
                            .filter(|option| option.market() == key)
                            .map(|option| StatementMark::Band(StatementBand::from(option))),
                    );
                }
                RuleKind::Level(level) => {
                    let Some(report) = report else {
                        continue;
                    };
                    marks.extend(level_marks(report, level, rule, key));
                }
                RuleKind::Point(point) => {
                    let Some(report) = report else {
                        continue;
                    };
                    marks.extend(point_marks(report, point, rule, key));
                }
                RuleKind::Series(series) => {
                    let Some(report) = report else {
                        continue;
                    };
                    if let Some(mark) = series_mark(report, series, rule, key) {
                        marks.push(mark);
                    }
                }
                RuleKind::Band(band) => {
                    let Some(report) = report else {
                        continue;
                    };
                    marks.extend(band_marks(report, band, rule, key));
                }
            }
        }
        marks
    }
}

/// The section and the rows of it that name `key` and pass `filter`.
fn matched_rows<'a>(
    report: &'a Report,
    section_name: &str,
    symbol_column: &str,
    key: &str,
    filter: &Option<CellFilter>,
) -> Option<(&'a Section, Vec<usize>)> {
    let section = report.section(section_name)?;
    let symbol = section.column(symbol_column)?;
    let filter = match filter {
        Some(filter) => Some((section.column(&filter.column)?, filter.value.as_str())),
        None => None,
    };
    let rows = section
        .rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            row.get(symbol)
                .is_some_and(|cell| market_key(cell.text()) == key)
                && filter.is_none_or(|(column, value)| {
                    row.get(column)
                        .is_some_and(|cell| cell.text().eq_ignore_ascii_case(value))
                })
        })
        .map(|(row, _)| row)
        .collect();
    Some((section, rows))
}

/// The levels one Level rule draws for `key`.
fn level_marks(report: &Report, rule: &LevelRule, source: &Rule, key: &str) -> Vec<StatementMark> {
    let Some((section, rows)) = matched_rows(
        report,
        &rule.section,
        &rule.symbol_column,
        key,
        &rule.filter,
    ) else {
        return Vec::new();
    };
    let Some(value) = section.column(&rule.value_column) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            let price = section.rows[row]
                .get(value)
                .and_then(|cell| number(cell.text()))?;
            Some(StatementMark::Level {
                rule: source.id,
                price,
                label: Some(source.name.clone()),
                style: rule.style,
            })
        })
        .collect()
}

/// The points one Point rule draws for `key`.
fn point_marks(report: &Report, rule: &PointRule, source: &Rule, key: &str) -> Vec<StatementMark> {
    let Some((section, rows)) = matched_rows(
        report,
        &rule.section,
        &rule.symbol_column,
        key,
        &rule.filter,
    ) else {
        return Vec::new();
    };
    let (Some(time), Some(value)) = (
        section.column(&rule.time_column),
        section.column(&rule.value_column),
    ) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            let at_ms = section.rows[row]
                .get(time)
                .and_then(|cell| parse_instant(cell.text()))?;
            let price = section.rows[row]
                .get(value)
                .and_then(|cell| number(cell.text()))?;
            Some(StatementMark::Point {
                rule: source.id,
                at_ms,
                price,
                label: Some(source.name.clone()),
                style: PointStyle::Marker(rule.shape),
            })
        })
        .collect()
}

/// The line one Series rule draws for `key`, its points in time order.
fn series_mark(
    report: &Report,
    rule: &SeriesRule,
    source: &Rule,
    key: &str,
) -> Option<StatementMark> {
    let (section, rows) = matched_rows(
        report,
        &rule.section,
        &rule.symbol_column,
        key,
        &rule.filter,
    )?;
    let time = section.column(&rule.time_column)?;
    let value = section.column(&rule.value_column)?;
    let mut points: Vec<(i64, f64)> = rows
        .into_iter()
        .filter_map(|row| {
            let at_ms = section.rows[row]
                .get(time)
                .and_then(|cell| parse_instant(cell.text()))?;
            let price = section.rows[row]
                .get(value)
                .and_then(|cell| number(cell.text()))?;
            Some((at_ms, price))
        })
        .collect();
    if points.is_empty() {
        return None;
    }
    points.sort_by_key(|(at, _)| *at);
    Some(StatementMark::Series {
        rule: source.id,
        points,
        style: rule.style,
    })
}

/// The bands one Band rule draws for `key`.
fn band_marks(report: &Report, rule: &BandRule, source: &Rule, key: &str) -> Vec<StatementMark> {
    let Some((section, rows)) = matched_rows(
        report,
        &rule.section,
        &rule.symbol_column,
        key,
        &rule.filter,
    ) else {
        return Vec::new();
    };
    let (Some(start), Some(end), Some(low), Some(high)) = (
        section.column(&rule.start_column),
        section.column(&rule.end_column),
        section.column(&rule.low_column),
        section.column(&rule.high_column),
    ) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| {
            let start_ms = section.rows[row]
                .get(start)
                .and_then(|cell| parse_instant(cell.text()))?;
            let end_ms = section.rows[row]
                .get(end)
                .and_then(|cell| parse_instant(cell.text()))?;
            let low = section.rows[row]
                .get(low)
                .and_then(|cell| number(cell.text()))?;
            let high = section.rows[row]
                .get(high)
                .and_then(|cell| number(cell.text()))?;
            Some(StatementMark::BandRange {
                rule: source.id,
                start_ms: start_ms.min(end_ms),
                end_ms: start_ms.max(end_ms),
                low: low.min(high),
                high: low.max(high),
                label: Some(source.name.clone()),
                style: rule.style,
            })
        })
        .collect()
}

/// A cell as a number: `1,234.5` and `-12` read; a dash or an empty cell does not.
fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() || text == "-" || text == "--" {
        return None;
    }
    text.chars()
        .filter(|character| !matches!(character, ',' | ' '))
        .collect::<String>()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::{
        AssetCategory, Cell, OptionRight, Position, Section, SoldOption, Trade,
    };

    fn report() -> Report {
        Report {
            sections: vec![Section {
                name: "Open Positions".into(),
                columns: vec![
                    "Symbol".into(),
                    "AssetClass".into(),
                    "CostBasisPrice".into(),
                ],
                rows: vec![
                    vec![
                        Cell::Text("AAPL".into()),
                        Cell::Text("STK".into()),
                        Cell::Text("187.4".into()),
                    ],
                    vec![
                        Cell::Text("AAPL".into()),
                        Cell::Text("OPT".into()),
                        Cell::Text("999".into()),
                    ],
                ],
            }],
        }
    }

    fn typed() -> ParsedPositions {
        ParsedPositions {
            positions: vec![Position {
                account: "U1234567".into(),
                conid: None,
                symbol: "AAPL".into(),
                description: "Apple Inc".into(),
                category: AssetCategory::Stock,
                listing_exchange: "NASDAQ".into(),
                currency: "USD".into(),
                fx_rate_to_base: None,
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
                fx_rate_to_base: None,
                mark_price: None,
                sold_at_ms: None,
                closed_at_ms: None,
                bought_back: None,
            }],
            ..ParsedPositions::default()
        }
    }

    fn point_report() -> Report {
        Report {
            sections: vec![Section {
                name: "Trades".into(),
                columns: vec![
                    "Symbol".into(),
                    "AssetClass".into(),
                    "DateTime".into(),
                    "Price".into(),
                ],
                rows: vec![vec![
                    Cell::Text("AAPL".into()),
                    Cell::Text("STK".into()),
                    Cell::Text("20261021;095643".into()),
                    Cell::Text("187.4".into()),
                ]],
            }],
        }
    }

    fn series() -> SeriesRule {
        SeriesRule {
            section: "Trades".into(),
            symbol_column: "Symbol".into(),
            time_column: "DateTime".into(),
            value_column: "Price".into(),
            filter: None,
            style: MarkStyle::Accent,
        }
    }

    fn band() -> BandRule {
        BandRule {
            section: "Trades".into(),
            symbol_column: "Symbol".into(),
            start_column: "DateTime".into(),
            end_column: "DateTime".into(),
            low_column: "Price".into(),
            high_column: "Price".into(),
            filter: None,
            style: MarkStyle::Accent,
        }
    }

    fn point(shape: PointShape) -> PointRule {
        PointRule {
            section: "Trades".into(),
            symbol_column: "Symbol".into(),
            time_column: "DateTime".into(),
            value_column: "Price".into(),
            filter: None,
            shape,
        }
    }

    fn level(style: MarkStyle) -> LevelRule {
        LevelRule {
            section: "Open Positions".into(),
            symbol_column: "Symbol".into(),
            value_column: "CostBasisPrice".into(),
            filter: Some(CellFilter {
                column: "AssetClass".into(),
                value: "STK".into(),
            }),
            style,
        }
    }

    #[test]
    fn a_market_gets_its_level_its_fills_and_its_bands() {
        let marks = RuleSet::default().evaluate(Some(&report()), &typed(), "aapl");
        assert_eq!(marks.len(), 3);
        assert!(matches!(marks[0], StatementMark::Level { price, .. } if price == 187.4));
        assert!(matches!(marks[1], StatementMark::Point { price, .. } if price == 187.4));
        assert!(matches!(&marks[2], StatementMark::Band(band) if band.strike == 210.0));
        assert!(
            RuleSet::default()
                .evaluate(Some(&report()), &typed(), "MSFT")
                .is_empty()
        );
    }

    #[test]
    fn a_level_rule_reads_its_section_column_row_and_filter() {
        let mut set = RuleSet::default();
        let id = set.add_level("Break even".into(), level(MarkStyle::Up));
        let marks = set.evaluate(Some(&report()), &typed(), "AAPL");
        assert_eq!(marks.len(), 4);
        assert!(matches!(
            &marks[3],
            StatementMark::Level { rule, price, label: Some(label), style }
                if *rule == id && *price == 187.4 && label == "Break even" && *style == MarkStyle::Up
        ));
        // The filter keeps the stock row and drops the option row at 999.
        assert!(!marks.iter().any(|mark| matches!(mark,
            StatementMark::Level { price, .. } if *price == 999.0)));
    }

    #[test]
    fn a_point_rule_reads_its_moment_value_and_shape() {
        let mut set = RuleSet::default();
        let id = set.add_point("Entry".into(), point(PointShape::Up));
        let marks = set.evaluate(Some(&point_report()), &ParsedPositions::default(), "AAPL");
        assert_eq!(marks.len(), 1);
        assert!(matches!(
            &marks[0],
            StatementMark::Point { rule, at_ms, price, label: Some(label), style: PointStyle::Marker(PointShape::Up) }
                if *rule == id && *at_ms == parse_instant("20261021;095643").unwrap()
                    && *price == 187.4 && label == "Entry"
        ));
    }

    #[test]
    fn a_series_rule_joins_its_rows_in_time_order() {
        let mut report = point_report();
        report.sections[0].rows.insert(
            0,
            vec![
                Cell::Text("AAPL".into()),
                Cell::Text("STK".into()),
                Cell::Text("20261020;095643".into()),
                Cell::Text("180".into()),
            ],
        );
        let mut set = RuleSet::default();
        let id = set.add_series("Line".into(), series());
        let marks = set.evaluate(Some(&report), &ParsedPositions::default(), "AAPL");
        let Some(StatementMark::Series { rule, points, .. }) = marks
            .iter()
            .find(|mark| matches!(mark, StatementMark::Series { .. }))
        else {
            panic!("no series: {marks:#?}");
        };
        assert_eq!(*rule, id);
        assert_eq!(points.len(), 2);
        assert!(points[0].0 < points[1].0, "the rows are in time order");
    }

    #[test]
    fn a_band_rule_reads_two_moments_and_two_prices() {
        let mut report = point_report();
        report.sections[0].columns.push("High".into());
        report.sections[0].rows[0].push(Cell::Text("190".into()));
        let mut rule = band();
        rule.high_column = "High".into();
        let mut set = RuleSet::default();
        let id = set.add_band("Range".into(), rule);
        let marks = set.evaluate(Some(&report), &ParsedPositions::default(), "AAPL");
        let Some(StatementMark::BandRange {
            rule,
            low,
            high,
            label: Some(label),
            ..
        }) = marks
            .iter()
            .find(|mark| matches!(mark, StatementMark::BandRange { .. }))
        else {
            panic!("no band: {marks:#?}");
        };
        assert_eq!(*rule, id);
        assert_eq!((*low, *high), (187.4, 190.0));
        assert_eq!(label, "Range");
    }

    #[test]
    fn a_market_a_level_names_is_gathered() {
        let mut set = RuleSet::default();
        set.add_level("Break even".into(), level(MarkStyle::Accent));
        assert!(
            set.by_market(Some(&report()), &ParsedPositions::default())["AAPL"]
                .iter()
                .any(|mark| matches!(mark, StatementMark::Level { price, .. } if *price == 187.4))
        );
    }

    #[test]
    fn a_built_in_cannot_be_removed_and_a_custom_rule_can() {
        let mut set = RuleSet::default();
        let id = set.add_level("Break even".into(), level(MarkStyle::Accent));
        assert!(!set.remove(RuleId::CostBasis));
        assert!(set.remove(id));
        assert!(set.rule(id).is_none());
    }

    #[test]
    fn a_rule_id_round_trips_as_its_key() {
        for id in [
            RuleId::CostBasis,
            RuleId::Fills,
            RuleId::SoldOptions,
            RuleId::Custom(7),
        ] {
            let json = serde_json::to_value(id).unwrap();
            assert_eq!(json, serde_json::json!(id.key()));
            let back: RuleId = serde_json::from_value(json).unwrap();
            assert_eq!(back, id);
        }
    }

    #[test]
    fn a_stored_set_gets_its_built_ins_back() {
        let stored = RuleSet {
            rules: vec![Rule {
                id: RuleId::Custom(1),
                name: "Mine".into(),
                kind: RuleKind::Level(level(MarkStyle::Accent)),
            }],
        }
        .normalized();
        let ids: Vec<RuleId> = stored.rules().iter().map(|rule| rule.id).collect();
        assert_eq!(
            ids,
            [
                RuleId::CostBasis,
                RuleId::Fills,
                RuleId::SoldOptions,
                RuleId::Custom(1)
            ]
        );
    }
}
