//! The sheet that defines the rules a chart draws from the statement: the app's own cost-basis,
//! fills and sold-option rules, then the Level rules a person adds. The draft is saved as it is
//! edited, under `ibkr.rules`, so every chart of the next statement uses it.

use crate::host::ibkr::IbkrSnapshot;
use crate::i18n::tr;
use crate::model::{CellFilter, LevelRule, LevelStyle, RuleId, RuleKind, RuleSet};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, sheet, size};
use crate::ui::theme;
use degenview_broker_core::Report;
use eframe::egui;

/// What the page keeps between frames while the sheet is open.
#[derive(Default)]
pub(super) struct RulesState {
    open: bool,
    draft: RuleSet,
    /// The custom rule the editor below the list is open on.
    selected: Option<RuleId>,
}

impl RulesState {
    /// Opens the sheet on the rules the source has now.
    pub(super) fn open(&mut self, snapshot: &IbkrSnapshot) {
        self.open = true;
        self.draft = (*snapshot.rules).clone();
        self.selected = None;
    }
}

fn style_label(style: LevelStyle) -> String {
    match style {
        LevelStyle::Accent => tr!("Accent").to_owned(),
        LevelStyle::Up => tr!("Up").to_owned(),
        LevelStyle::Down => tr!("Down").to_owned(),
    }
}

const STYLES: [LevelStyle; 3] = [LevelStyle::Accent, LevelStyle::Up, LevelStyle::Down];

/// The sheet, when it is open. Returns the rules to save after an edit; Done or Esc closes it.
pub(super) fn show(
    ctx: &egui::Context,
    state: &mut RulesState,
    report: Option<&Report>,
) -> Option<RuleSet> {
    if !state.open {
        return None;
    }
    let mut changed = false;
    let mut close = false;
    let (_, escaped) =
        sheet::show_escapable(ctx, egui::Id::unique("ibkr-rules-sheet"), 620.0, |ui| {
            ui.add_space(24.0);
            sheet::inset(ui, |ui| {
                sheet::header(
                    ui,
                    Icon::Sliders,
                    tr!("Rules"),
                    tr!(
                        "Define the marks a chart of a market draws from the statement. The app's \
                         own rules come first."
                    ),
                    theme::ACCENT,
                );
                ui.add_space(12.0);
                if report.is_none() {
                    ui.label(kit::text(
                        tr!("Refresh the statement to read its sections and columns."),
                        size::CAPTION + 0.5,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.add_space(8.0);
                }

                ui.label(kit::text(
                    tr!("The app's own rules"),
                    size::CAPTION,
                    kit::SEMIBOLD,
                    theme::text_tertiary(),
                ));
                ui.add_space(4.0);
                for id in RuleId::BUILT_IN {
                    ui.horizontal(|ui| {
                        ui.set_min_height(28.0);
                        ui.label(kit::text(
                            state.draft.label(id),
                            size::BODY,
                            kit::REGULAR,
                            theme::text_primary(),
                        ));
                    });
                }

                ui.add_space(10.0);
                kit::divider(ui);
                ui.add_space(8.0);
                egui::ScrollArea::vertical()
                    .id_salt("ibkr-rule-list")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let ids: Vec<RuleId> = state
                            .draft
                            .rules()
                            .iter()
                            .map(|rule| rule.id)
                            .filter(|id| !id.is_built_in())
                            .collect();
                        if ids.is_empty() {
                            ui.label(kit::text(
                                tr!("No rules of your own yet."),
                                size::BODY,
                                kit::REGULAR,
                                theme::text_tertiary(),
                            ));
                        }
                        let mut delete = None;
                        for id in ids {
                            let Some(rule) = state.draft.rule(id) else {
                                continue;
                            };
                            let name = rule.name.clone();
                            let detail = match &rule.kind {
                                RuleKind::Level(level) => {
                                    format!("{} · {}", level.section, level.value_column)
                                }
                                _ => String::new(),
                            };
                            ui.horizontal(|ui| {
                                ui.set_min_height(30.0);
                                let selected = state.selected == Some(id);
                                if kit::push_button(ui, None, &name, true).clicked() {
                                    state.selected = Some(id);
                                } else if selected {
                                    state.selected = Some(id);
                                }
                                ui.label(kit::text(
                                    detail,
                                    size::CAPTION,
                                    kit::REGULAR,
                                    theme::text_tertiary(),
                                ));
                                if icons::button(
                                    ui,
                                    Icon::Trash,
                                    22.0,
                                    theme::text_secondary(),
                                    tr!("Delete"),
                                )
                                .clicked()
                                {
                                    delete = Some(id);
                                }
                            });
                        }
                        if let Some(id) = delete {
                            state.draft.remove(id);
                            if state.selected == Some(id) {
                                state.selected = None;
                            }
                            changed = true;
                        }
                    });

                ui.add_space(6.0);
                if kit::push_button(ui, Some(Icon::Plus), tr!("Add level rule"), true).clicked() {
                    let level = first_level(report);
                    let id = state.draft.add_level(tr!("My level").to_owned(), level);
                    state.selected = Some(id);
                    changed = true;
                }

                if let Some(id) = state.selected
                    && state.draft.rule(id).is_some()
                {
                    ui.add_space(12.0);
                    kit::divider(ui);
                    ui.add_space(8.0);
                    let rule = state.draft.rule(id).cloned().expect("the selected rule");
                    if let Some((name, kind)) = editor(ui, id, rule.name, rule.kind, report) {
                        state.draft.replace(id, name, kind);
                        changed = true;
                    }
                }
            });
            sheet::footer(ui, |ui| {
                if kit::sheet_button(ui, tr!("Done"), true, true).clicked() {
                    close = true;
                }
            });
        });
    if close || escaped {
        state.open = false;
    }
    changed.then(|| state.draft.clone())
}

/// The first sensible section and columns for a new Level rule.
fn first_level(report: Option<&Report>) -> LevelRule {
    let section = report
        .and_then(|report| report.sections.first())
        .map(|section| section.name.clone())
        .unwrap_or_default();
    let column = |name: &str| {
        report
            .and_then(|report| report.section(&section))
            .and_then(|section| {
                section
                    .columns
                    .iter()
                    .find(|column| column.eq_ignore_ascii_case(name))
                    .cloned()
                    .or_else(|| section.columns.first().cloned())
            })
            .unwrap_or_else(|| name.to_owned())
    };
    let symbol_column = column("Symbol");
    let value_column = column("CostBasisPrice");
    LevelRule {
        section,
        symbol_column,
        value_column,
        filter: None,
        style: LevelStyle::Accent,
    }
}

/// The fields of one custom Level rule. Returns the name and kind when any of them changed.
fn editor(
    ui: &mut egui::Ui,
    id: RuleId,
    mut name: String,
    kind: RuleKind,
    report: Option<&Report>,
) -> Option<(String, RuleKind)> {
    let RuleKind::Level(mut level) = kind else {
        return None;
    };
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Name"),
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        let field = ui.scope_id().with(("ibkr-rule-name", id));
        let response = kit::field_frame(false)
            .show(ui, |ui| {
                kit::plain_field(
                    ui,
                    field,
                    &mut name,
                    tr!("My level"),
                    size::BODY,
                    kit::REGULAR,
                    260.0,
                )
            })
            .inner;
        if response.changed() {
            changed = true;
        }
    });

    let sections: Vec<String> = report
        .map(|report| {
            report
                .sections
                .iter()
                .map(|section| section.name.clone())
                .collect()
        })
        .unwrap_or_default();
    ui.add_space(6.0);
    changed |= picker_row(ui, tr!("Section"), &sections, &mut level.section);
    let columns: Vec<String> = report
        .and_then(|report| report.section(&level.section))
        .map(|section| section.columns.clone())
        .unwrap_or_default();
    changed |= picker_row(ui, tr!("Symbol column"), &columns, &mut level.symbol_column);
    changed |= picker_row(ui, tr!("Value column"), &columns, &mut level.value_column);

    ui.add_space(6.0);
    let mut filtered = level.filter.is_some();
    ui.horizontal(|ui| {
        let response = kit::switch(ui, &mut filtered, tr!("Only rows where"));
        ui.label(kit::text(
            tr!("Only rows where"),
            size::BODY,
            kit::REGULAR,
            theme::text_primary(),
        ));
        if response.clicked() {
            level.filter = filtered.then(|| CellFilter {
                column: columns.first().cloned().unwrap_or_default(),
                value: String::new(),
            });
            changed = true;
        }
    });
    if let Some(filter) = &mut level.filter {
        ui.add_space(4.0);
        changed |= picker_row(ui, tr!("Column"), &columns, &mut filter.column);
        ui.horizontal(|ui| {
            ui.label(kit::text(
                tr!("Value"),
                size::CAPTION,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            let field = ui.scope_id().with(("ibkr-rule-filter", id));
            let response = kit::field_frame(false)
                .show(ui, |ui| {
                    kit::plain_field(
                        ui,
                        field,
                        &mut filter.value,
                        "",
                        size::BODY,
                        kit::REGULAR,
                        180.0,
                    )
                })
                .inner;
            if response.changed() {
                changed = true;
            }
        });
    }

    ui.add_space(6.0);
    let labels: Vec<String> = STYLES.iter().map(|style| style_label(*style)).collect();
    let selected = STYLES
        .iter()
        .position(|style| *style == level.style)
        .unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Style"),
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        if let Some(index) = kit::menu_picker_fitted(ui, 120.0, &labels, selected, true) {
            level.style = STYLES[index];
            changed = true;
        }
    });

    changed.then_some((name, RuleKind::Level(level)))
}

/// A caption and a pull-down over `choices`, writing the chosen one back into `value`.
fn picker_row(ui: &mut egui::Ui, caption: &str, choices: &[String], value: &mut String) -> bool {
    let selected = choices
        .iter()
        .position(|choice| choice.eq_ignore_ascii_case(value));
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(kit::text(
            caption,
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        if let Some(index) = kit::menu_picker_hinted(
            ui,
            220.0,
            choices,
            selected.unwrap_or(usize::MAX),
            !choices.is_empty(),
            value,
        ) {
            *value = choices[index].clone();
            changed = true;
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::{Screen, gallery_dir};
    use crate::ui::theme::AppTheme;
    use degenview_broker_core::{Report, Section};
    use eframe::egui::vec2;

    fn report() -> Report {
        Report {
            sections: vec![Section {
                name: "Open Positions".into(),
                columns: vec![
                    "Symbol".into(),
                    "AssetClass".into(),
                    "CostBasisPrice".into(),
                    "MarkPrice".into(),
                ],
                rows: vec![],
            }],
        }
    }

    fn opened(report: &Report) -> RulesState {
        let mut state = RulesState::default();
        let snapshot = IbkrSnapshot {
            report: Some(std::sync::Arc::new(report.clone())),
            ..IbkrSnapshot::default()
        };
        state.open(&snapshot);
        let level = first_level(Some(report));
        let id = state.draft.add_level("Break even".to_owned(), level);
        state.selected = Some(id);
        state
    }

    #[test]
    fn a_new_level_starts_on_the_first_section_and_its_columns() {
        let level = first_level(Some(&report()));
        assert_eq!(level.section, "Open Positions");
        assert_eq!(level.symbol_column, "Symbol");
        assert_eq!(level.value_column, "CostBasisPrice");
    }

    #[test]
    fn the_editor_saves_and_closes() {
        let report = report();
        let mut state = opened(&report);
        let mut output = Screen::new(vec2(900.0, 700.0)).run(Vec::new(), |ui| {
            let changed = show(ui.ctx(), &mut state, Some(&report));
            assert!(changed.is_none(), "nothing changed in a still frame");
        });
        output.textures_delta.clear();
    }

    /// The sheet in both themes: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib
    /// ibkr_rules_editor_gallery -- --ignored`.
    #[test]
    #[ignore = "writes images for a person to look at: DEGENVIEW_GALLERY_DIR=… cargo test --lib ibkr_rules_editor_gallery -- --ignored"]
    fn ibkr_rules_editor_gallery() {
        let report = report();
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let mut screen = Screen::new(vec2(900.0, 700.0));
            crate::ui::theme::apply(&screen.ctx, app_theme);
            let mut state = opened(&report);
            let mut output = None;
            for _ in 0..4 {
                output = Some(screen.run(Vec::new(), |ui| {
                    ui.painter()
                        .rect_filled(ui.max_rect(), 0.0, theme::background());
                    show(ui.ctx(), &mut state, Some(&report));
                }));
            }
            if let Some(output) = output
                && gallery_dir().is_some()
            {
                screen.save(&format!("ibkr-rules-editor-{name}"), output);
            }
        }
    }
}
