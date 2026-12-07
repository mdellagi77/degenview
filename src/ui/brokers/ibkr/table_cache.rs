//! Measured table layouts kept between frames. A statement does not change while the user scrolls,
//! so the raw table's columns and widths should be measured only when the statement, its column
//! choices or the language change — not on every frame.

use crate::host::ibkr::IbkrSnapshot;
use crate::model::statement::columns::{EffectiveColumns, SectionColumns};
use crate::ui::kit::table;
use degenview_broker_core::{Cell, Section};
use eframe::egui::Ui;
use std::collections::HashMap;

/// The measured layout of a raw section table.
#[derive(Clone, Debug)]
pub(super) struct RawTable {
    /// The choices the measurement was made for; a change makes it stale.
    pub choices: Option<SectionColumns>,
    /// The columns the table draws, in order.
    pub effective: EffectiveColumns,
    /// One width per effective column.
    pub widths: Vec<f32>,
}

#[derive(Default)]
pub(super) struct TableCache {
    key: Option<(u64, u64)>,
    raw: HashMap<String, RawTable>,
}

impl TableCache {
    /// Clears every measurement when the statement, the column choices or the language changed. The
    /// two numbers are the host's revision and the language's.
    fn refresh(&mut self, snapshot: &IbkrSnapshot) {
        let key = (snapshot.revision, crate::i18n::revision());
        if self.key != Some(key) {
            self.raw.clear();
            self.key = Some(key);
        }
    }

    /// The measured raw table for `section`, computed once for these choices.
    pub(super) fn raw(
        &mut self,
        ui: &Ui,
        snapshot: &IbkrSnapshot,
        section: &Section,
        choices: Option<&SectionColumns>,
    ) -> &RawTable {
        self.refresh(snapshot);
        let stale = self
            .raw
            .get(&section.name)
            .is_none_or(|table| table.choices.as_ref() != choices);
        if stale {
            let effective = match choices {
                Some(choices) => choices.effective(section),
                None => SectionColumns::defaults(section).effective(section),
            };
            let widths = effective
                .columns
                .iter()
                .map(|column| {
                    table::texts_width(
                        ui,
                        80.0,
                        section
                            .rows
                            .iter()
                            .map(|row| row.get(column.source).map_or("", Cell::text)),
                    )
                })
                .collect();
            self.raw.insert(
                section.name.clone(),
                RawTable {
                    choices: choices.cloned(),
                    effective,
                    widths,
                },
            );
        }
        &self.raw[&section.name]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_broker_core::Cell;
    use eframe::egui;

    fn measure(
        ctx: &egui::Context,
        cache: &mut TableCache,
        snapshot: &IbkrSnapshot,
        section: &Section,
    ) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let table = cache.raw(ui, snapshot, section, None);
            assert_eq!(table.widths.len(), 1);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_measured_raw_table_is_reused_until_the_statement_changes() {
        let ctx = egui::Context::default();
        let mut cache = TableCache::default();
        let snapshot = IbkrSnapshot {
            revision: 1,
            ..IbkrSnapshot::default()
        };
        let section = Section {
            name: "Cash Transactions".to_owned(),
            columns: vec!["Symbol".to_owned()],
            rows: vec![vec![Cell::Text("AAPL".to_owned())]],
        };
        measure(&ctx, &mut cache, &snapshot, &section);
        assert_eq!(cache.raw.len(), 1, "the measurement is kept");
        measure(&ctx, &mut cache, &snapshot, &section);
        assert_eq!(cache.raw.len(), 1, "the second frame reuses it");
        let newer = IbkrSnapshot {
            revision: 2,
            ..IbkrSnapshot::default()
        };
        measure(&ctx, &mut cache, &newer, &section);
        assert_eq!(cache.raw.len(), 1, "a new statement measures again");
    }
}
