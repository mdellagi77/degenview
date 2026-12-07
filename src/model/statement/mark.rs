//! A mark a statement puts on a chart, before the chart knows what kind of statement produced it:
//! a price level, a fill, and later series and bands.
//!
//! The workspace builds these from a statement; the chart card paints them. They carry no broker
//! type, so the chart no longer needs to know what a `Position`, a `Trade` or a `SoldOption` is.
//! A kind is added here when a painter for it exists, never before: a mark the painter cannot draw
//! is a mark the chart would silently lose.

/// Which side of the market a fill was made on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementSide {
    Buy,
    Sell,
}

/// One mark on a chart, in the chart's own price and time terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StatementMark {
    /// A horizontal price level.
    Level { price: f64 },
    /// A fill at one moment, at the price the statement reports, naming how much it was for.
    Point {
        at_ms: i64,
        price: f64,
        quantity: f64,
        side: StatementSide,
    },
}
