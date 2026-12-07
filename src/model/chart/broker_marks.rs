//! The three switches an older layout kept for a statement's marks, read so a hidden mark stays
//! hidden after the marks became rules. New layouts keep the hidden rule ids instead.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::model::statement::rule::RuleId;

/// Which of a statement's marks an older layout drew, one switch per kind.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct BrokerMarks {
    pub cost_basis: bool,
    pub trades: bool,
    pub sold_options: bool,
}

impl Default for BrokerMarks {
    fn default() -> Self {
        Self {
            cost_basis: true,
            trades: true,
            sold_options: true,
        }
    }
}

impl BrokerMarks {
    /// Whether every mark is drawn. A chart row that has not changed the defaults leaves the
    /// field out, so a layout an older build writes is unchanged and reads back the same.
    pub fn all_shown(&self) -> bool {
        *self == Self::default()
    }

    /// The rules these older switches hid, for a layout stored before rules had ids.
    pub fn hidden_rules(self) -> BTreeSet<RuleId> {
        let mut hidden = BTreeSet::new();
        if !self.cost_basis {
            hidden.insert(RuleId::CostBasis);
        }
        if !self.trades {
            hidden.insert(RuleId::Fills);
        }
        if !self.sold_options {
            hidden.insert(RuleId::SoldOptions);
        }
        hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_row_reads_as_every_mark_shown() {
        let marks: BrokerMarks = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(marks.all_shown());
        let row = serde_json::to_value(BrokerMarks::default()).unwrap();
        assert_eq!(
            row,
            serde_json::json!({
                "cost_basis": true,
                "trades": true,
                "sold_options": true,
            })
        );
        let hidden = BrokerMarks {
            sold_options: false,
            ..BrokerMarks::default()
        };
        let back: BrokerMarks =
            serde_json::from_value(serde_json::to_value(hidden).unwrap()).unwrap();
        assert_eq!(back, hidden);
    }

    #[test]
    fn the_old_switches_become_hidden_rules() {
        let marks = BrokerMarks {
            cost_basis: true,
            trades: false,
            sold_options: false,
        };
        assert_eq!(
            marks.hidden_rules(),
            BTreeSet::from([RuleId::Fills, RuleId::SoldOptions])
        );
    }
}
