//! A mark a statement puts on a chart, before the chart knows what kind of statement produced it:
//! a price level, a fill, and a sold option's band.
//!
//! The workspace builds these from a statement; the chart card paints them. They carry no broker
//! type, so the chart no longer needs to know what a `Position`, a `Trade` or a `SoldOption` is.
//! A kind is added here when a painter for it exists, never before: a mark the painter cannot draw
//! is a mark the chart would silently lose.

use super::rule::RuleId;
use degenview_broker_core::{OptionRight, SoldOption};
use serde::{Deserialize, Serialize};

/// Which side of the market a fill was made on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementSide {
    Buy,
    Sell,
}

/// Whether a sold option was a call or a put: what its band's colour says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementRight {
    Call,
    Put,
}

/// How a point is drawn on the chart.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum PointShape {
    #[default]
    Dot,
    Up,
    Down,
}

/// What a point stands for: a fill the statement reports, or a mark a rule places.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PointStyle {
    Fill { quantity: f64, side: StatementSide },
    Marker(PointShape),
}

/// The colour a rule's level, series or band is drawn in.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum MarkStyle {
    #[default]
    Accent,
    Up,
    Down,
}

/// One mark on a chart, in the chart's own price and time terms.
#[derive(Clone, Debug, PartialEq)]
pub enum StatementMark {
    /// A horizontal price level.
    Level {
        rule: RuleId,
        price: f64,
        /// What the level says; `None` is the built-in cost-basis label.
        label: Option<String>,
        style: MarkStyle,
    },
    /// A point at one moment and price: a fill, or a mark a rule places.
    Point {
        rule: RuleId,
        at_ms: i64,
        price: f64,
        /// What the point says beside it; `None` is a fill's own `quantity x price`.
        label: Option<String>,
        style: PointStyle,
    },
    /// A series of points joined in time, one per row the rule read.
    Series {
        rule: RuleId,
        points: Vec<(i64, f64)>,
        style: MarkStyle,
    },
    /// A shaded band between two moments and two prices.
    BandRange {
        rule: RuleId,
        start_ms: i64,
        end_ms: i64,
        low: f64,
        high: f64,
        label: Option<String>,
        style: MarkStyle,
    },
    /// A sold option's band: the strike, the premium, and the day its trade ends.
    Band(StatementBand),
}

/// A sold option in the chart's own terms, before it is laid out as a band.
#[derive(Clone, Debug, PartialEq)]
pub struct StatementBand {
    pub strike: f64,
    pub premium: f64,
    pub contracts: f64,
    pub currency: String,
    pub right: StatementRight,
    /// The moment the short was opened, when the statement's fills name it.
    pub sold_at_ms: Option<i64>,
    /// The moment the trade ends: its expiry, or the moment it was closed, whichever came first.
    pub ends_at: i64,
    /// Whether the account has closed it.
    pub closed: bool,
    /// What it was bought back at, once it was.
    pub bought_back: Option<f64>,
    /// What the trade made, once it ended.
    pub profit: Option<f64>,
}

impl StatementMark {
    /// The rule that produced this mark.
    pub fn rule(&self) -> RuleId {
        match self {
            Self::Level { rule, .. }
            | Self::Point { rule, .. }
            | Self::Series { rule, .. }
            | Self::BandRange { rule, .. } => *rule,
            Self::Band(_) => RuleId::SoldOptions,
        }
    }
}

impl StatementBand {
    /// The share price the trade breaks even at: the premium on top of the strike for a call,
    /// under it for a put.
    pub fn breakeven(&self) -> f64 {
        match self.right {
            StatementRight::Call => self.strike + self.premium,
            StatementRight::Put => self.strike - self.premium,
        }
    }
}

impl From<&SoldOption> for StatementBand {
    fn from(option: &SoldOption) -> Self {
        Self {
            strike: option.strike,
            premium: option.premium,
            contracts: option.contracts,
            currency: option.currency.clone(),
            right: match option.right {
                OptionRight::Call => StatementRight::Call,
                OptionRight::Put => StatementRight::Put,
            },
            sold_at_ms: option.sold_at_ms,
            ends_at: option.ends_at(),
            closed: option.is_closed(),
            bought_back: option.bought_back,
            profit: option.profit(),
        }
    }
}
