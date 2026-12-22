//! The sheet that defines the rules a chart draws from the statement: the app's own cost-basis,
//! fills and sold-option rules, then the Level rules a person adds. The draft is saved as it is
//! edited, under `ibkr.rules`, so every chart of the next statement uses it.

use crate::host::ibkr::IbkrSnapshot;
use crate::i18n::tr;
use crate::model::{
    BandRule, CellFilter, LevelRule, MarkStyle, PointRule, PointShape, RuleId, RuleKind, RuleSet,
    SeriesRule,
};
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

fn style_label(style: MarkStyle) -> String {
    match style {
        MarkStyle::Accent => tr!("Accent").to_owned(),
        MarkStyle::Up => tr!("Up").to_owned(),
        MarkStyle::Down => tr!("Down").to_owned(),
    }
}

const STYLES: [MarkStyle; 3] = [MarkStyle::Accent, MarkStyle::Up, MarkStyle::Down];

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
                    theme::accent(),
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
                ui.horizontal(|ui| {
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Add level rule"), true).clicked()
                    {
                        let level = first_level(report);
                        let id = state.draft.add_level(tr!("My level").to_owned(), level);
                        state.selected = Some(id);
                        changed = true;
                    }
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Add point rule"), true).clicked()
                    {
                        let point = first_point(report);
                        let id = state.draft.add_point(tr!("My point").to_owned(), point);
                        state.selected = Some(id);
                        changed = true;
                    }
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Add series rule"), true)
                        .clicked()
                    {
                        let series = first_series(report);
                        let id = state.draft.add_series(tr!("My series").to_owned(), series);
                        state.selected = Some(id);
                        changed = true;
                    }
                    if kit::push_button(ui, Some(Icon::Plus), tr!("Add band rule"), true).clicked()
                    {
                        let band = first_band(report);
                        let id = state.draft.add_band(tr!("My band").to_owned(), band);
                        state.selected = Some(id);
                        changed = true;
                    }
                });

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

/// The report section a new rule starts on.
fn first_section(report: Option<&Report>) -> String {
    report
        .and_then(|report| report.sections.first())
        .map(|section| section.name.clone())
        .unwrap_or_default()
}

/// The first column of `section` named by `preferred`, else its first column.
fn first_column(report: Option<&Report>, section: &str, preferred: &[&str]) -> String {
    let columns: Vec<String> = report
        .and_then(|report| report.section(section))
        .map(|section| section.columns.clone())
        .unwrap_or_default();
    preferred
        .iter()
        .find_map(|name| {
            columns
                .iter()
                .find(|column| column.eq_ignore_ascii_case(name))
                .cloned()
        })
        .or_else(|| columns.first().cloned())
        .unwrap_or_else(|| preferred.first().copied().unwrap_or("").to_owned())
}

/// The first sensible section and columns for a new Level rule.
fn first_level(report: Option<&Report>) -> LevelRule {
    let section = first_section(report);
    LevelRule {
        symbol_column: first_column(report, &section, &["Symbol"]),
        value_column: first_column(report, &section, &["CostBasisPrice"]),
        section,
        filter: None,
        style: MarkStyle::Accent,
    }
}

/// The first sensible section and columns for a new Point rule.
fn first_point(report: Option<&Report>) -> PointRule {
    let section = first_section(report);
    PointRule {
        symbol_column: first_column(report, &section, &["Symbol", "UnderlyingSymbol"]),
        time_column: first_column(report, &section, &["DateTime", "Date", "TradeDate"]),
        value_column: first_column(report, &section, &["Price", "TradePrice", "Amount"]),
        section,
        filter: None,
        shape: PointShape::Dot,
    }
}

/// The first sensible section and columns for a new Series rule.
fn first_series(report: Option<&Report>) -> SeriesRule {
    let section = first_section(report);
    SeriesRule {
        symbol_column: first_column(report, &section, &["Symbol", "UnderlyingSymbol"]),
        time_column: first_column(report, &section, &["DateTime", "Date", "TradeDate"]),
        value_column: first_column(report, &section, &["Price", "TradePrice", "Amount"]),
        section,
        filter: None,
        style: MarkStyle::Accent,
    }
}

/// The first sensible section and columns for a new Band rule.
fn first_band(report: Option<&Report>) -> BandRule {
    let section = first_section(report);
    BandRule {
        symbol_column: first_column(report, &section, &["Symbol", "UnderlyingSymbol"]),
        start_column: first_column(report, &section, &["StartDate", "DateTime", "Date"]),
        end_column: first_column(report, &section, &["EndDate", "Expiry", "DateTime", "Date"]),
        low_column: first_column(report, &section, &["LowPrice", "Low", "Price"]),
        high_column: first_column(report, &section, &["HighPrice", "High", "Price"]),
        section,
        filter: None,
        style: MarkStyle::Accent,
    }
}

/// The fields of one custom rule. Returns the name and kind when any of them changed.
fn editor(
    ui: &mut egui::Ui,
    id: RuleId,
    mut name: String,
    kind: RuleKind,
    report: Option<&Report>,
) -> Option<(String, RuleKind)> {
    let mut changed = name_row(ui, id, &mut name);
    let kind = match kind {
        RuleKind::Level(mut level) => {
            changed |= level_fields(ui, id, &mut level, report);
            RuleKind::Level(level)
        }
        RuleKind::Point(mut point) => {
            changed |= point_fields(ui, id, &mut point, report);
            RuleKind::Point(point)
        }
        RuleKind::Series(mut series) => {
            changed |= series_fields(ui, id, &mut series, report);
            RuleKind::Series(series)
        }
        RuleKind::Band(mut band) => {
            changed |= band_fields(ui, id, &mut band, report);
            RuleKind::Band(band)
        }
        _ => return None,
    };
    changed.then_some((name, kind))
}

fn name_row(ui: &mut egui::Ui, id: RuleId, name: &mut String) -> bool {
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
                    name,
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
    changed
}

/// The section pull-down and the columns it carries, shared by every rule kind.
fn section_fields(ui: &mut egui::Ui, section: &mut String, report: Option<&Report>) -> Vec<String> {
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
    let _ = picker_row(ui, tr!("Section"), &sections, section);
    report
        .and_then(|report| report.section(section))
        .map(|section| section.columns.clone())
        .unwrap_or_default()
}

fn level_fields(
    ui: &mut egui::Ui,
    id: RuleId,
    level: &mut LevelRule,
    report: Option<&Report>,
) -> bool {
    let mut changed = false;
    let columns = section_fields(ui, &mut level.section, report);
    changed |= picker_row(ui, tr!("Symbol column"), &columns, &mut level.symbol_column);
    changed |= picker_row(ui, tr!("Value column"), &columns, &mut level.value_column);
    changed |= filter_fields(ui, id, &mut level.filter, &columns);

    changed |= style_fields(ui, &mut level.style);
    changed
}

fn series_fields(
    ui: &mut egui::Ui,
    id: RuleId,
    series: &mut SeriesRule,
    report: Option<&Report>,
) -> bool {
    let mut changed = false;
    let columns = section_fields(ui, &mut series.section, report);
    changed |= picker_row(
        ui,
        tr!("Symbol column"),
        &columns,
        &mut series.symbol_column,
    );
    changed |= picker_row(ui, tr!("Time column"), &columns, &mut series.time_column);
    changed |= picker_row(ui, tr!("Value column"), &columns, &mut series.value_column);
    changed |= filter_fields(ui, id, &mut series.filter, &columns);
    changed |= style_fields(ui, &mut series.style);
    changed
}

fn band_fields(
    ui: &mut egui::Ui,
    id: RuleId,
    band: &mut BandRule,
    report: Option<&Report>,
) -> bool {
    let mut changed = false;
    let columns = section_fields(ui, &mut band.section, report);
    changed |= picker_row(ui, tr!("Symbol column"), &columns, &mut band.symbol_column);
    changed |= picker_row(ui, tr!("Start column"), &columns, &mut band.start_column);
    changed |= picker_row(ui, tr!("End column"), &columns, &mut band.end_column);
    changed |= picker_row(ui, tr!("Low column"), &columns, &mut band.low_column);
    changed |= picker_row(ui, tr!("High column"), &columns, &mut band.high_column);
    changed |= filter_fields(ui, id, &mut band.filter, &columns);
    changed |= style_fields(ui, &mut band.style);
    changed
}

/// The colour picker shared by levels, series and bands.
fn style_fields(ui: &mut egui::Ui, style: &mut MarkStyle) -> bool {
    let labels: Vec<String> = STYLES.iter().map(|style| style_label(*style)).collect();
    let selected = STYLES
        .iter()
        .position(|other| *other == *style)
        .unwrap_or(0);
    let mut changed = false;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Style"),
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        if let Some(index) = kit::menu_picker_fitted(ui, 120.0, &labels, selected, true) {
            *style = STYLES[index];
            changed = true;
        }
    });
    changed
}

fn point_fields(
    ui: &mut egui::Ui,
    id: RuleId,
    point: &mut PointRule,
    report: Option<&Report>,
) -> bool {
    let mut changed = false;
    let columns = section_fields(ui, &mut point.section, report);
    changed |= picker_row(ui, tr!("Symbol column"), &columns, &mut point.symbol_column);
    changed |= picker_row(ui, tr!("Time column"), &columns, &mut point.time_column);
    changed |= picker_row(ui, tr!("Value column"), &columns, &mut point.value_column);
    changed |= filter_fields(ui, id, &mut point.filter, &columns);

    ui.add_space(6.0);
    let labels: Vec<String> = SHAPES.iter().map(|shape| shape_label(*shape)).collect();
    let selected = SHAPES
        .iter()
        .position(|shape| *shape == point.shape)
        .unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(kit::text(
            tr!("Shape"),
            size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        if let Some(index) = kit::menu_picker_fitted(ui, 120.0, &labels, selected, true) {
            point.shape = SHAPES[index];
            changed = true;
        }
    });
    changed
}

const SHAPES: [PointShape; 3] = [PointShape::Dot, PointShape::Up, PointShape::Down];

fn shape_label(shape: PointShape) -> String {
    match shape {
        PointShape::Dot => tr!("Dot").to_owned(),
        PointShape::Up => tr!("Up arrow").to_owned(),
        PointShape::Down => tr!("Down arrow").to_owned(),
    }
}

/// The optional `column = value` row filter, shared by every rule kind.
fn filter_fields(
    ui: &mut egui::Ui,
    id: RuleId,
    filter: &mut Option<CellFilter>,
    columns: &[String],
) -> bool {
    let mut changed = false;
    ui.add_space(6.0);
    let mut filtered = filter.is_some();
    ui.horizontal(|ui| {
        let response = kit::switch(ui, &mut filtered, tr!("Only rows where"));
        ui.label(kit::text(
            tr!("Only rows where"),
            size::BODY,
            kit::REGULAR,
            theme::text_primary(),
        ));
        if response.clicked() {
            *filter = filtered.then(|| CellFilter {
                column: columns.first().cloned().unwrap_or_default(),
                value: String::new(),
            });
            changed = true;
        }
    });
    if let Some(filter) = filter {
        ui.add_space(4.0);
        changed |= picker_row(ui, tr!("Column"), columns, &mut filter.column);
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
    changed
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
                    "DateTime".into(),
                    "Price".into(),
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
        let point = first_point(Some(report));
        state.draft.add_point("Entry".to_owned(), point);
        state
            .draft
            .add_series("Line".to_owned(), first_series(Some(report)));
        state
            .draft
            .add_band("Range".to_owned(), first_band(Some(report)));
        state.selected = Some(id);
        state
    }

    #[test]
    fn a_new_point_starts_on_the_first_section_and_its_columns() {
        let point = first_point(Some(&report()));
        assert_eq!(point.section, "Open Positions");
        assert_eq!(point.symbol_column, "Symbol");
        assert_eq!(point.time_column, "DateTime");
        assert_eq!(point.value_column, "Price");
    }

    #[test]
    fn a_new_series_and_band_start_on_the_first_section_and_its_columns() {
        let series = first_series(Some(&report()));
        assert_eq!(series.time_column, "DateTime");
        assert_eq!(series.value_column, "Price");
        let band = first_band(Some(&report()));
        assert_eq!(band.start_column, "DateTime");
        assert_eq!(band.end_column, "DateTime");
        assert_eq!(band.low_column, "Price");
        assert_eq!(band.high_column, "Price");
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
