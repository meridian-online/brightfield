//! `generate-rows` in the window: build a synthetic table from an integer
//! series, a date/timestamp spine, repeated rows with optional expressions and
//! random seed, or inline typed values, asked in a form in the inspector's
//! Operation section.
//!
//! It starts from `ctrl-g` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. It opens in `series` mode from 1 to 10
//! so the preview renders at once and Enter keeps the step
//! (`table_generated_series`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

use super::form::{
    caption, choice_row, free_column_name, note, scroll_form, stepped_int_field, text_field,
    SteppedIntField,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::protocol::ui_font;

/// Maximum height of scrollable column and row editors in `repeat`/`values`
/// modes so controls below stay in reach at narrow viewports.
const EDITOR_LIST_MAX_HEIGHT: f32 = 160.0;

const MODES: [(&str, &str); 4] = [
    ("series", "series"),
    ("dates", "dates"),
    ("repeat", "repeat"),
    ("values", "inline values"),
];

const INCLUSIVE_OPTIONS: [(&str, &str); 2] = [("true", "inclusive"), ("false", "exclusive")];

const INTERVAL_PRESETS: [(&str, &str); 4] = [
    ("1 day", "1 day"),
    ("1 week", "1 week"),
    ("1 month", "1 month"),
    ("1 hour", "1 hour"),
];

const ALL_MODE_KEYS: [&str; 12] = [
    "start",
    "stop",
    "step",
    "inclusive",
    "start_date",
    "end_date",
    "interval",
    "count",
    "seed",
    "column",
    "columns",
    "rows",
];

/// One column definition in `generate-rows`'s `columns` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct GeneratedColumn {
    name: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    ty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expression: Option<String>,
}

fn parse_columns(text: &str) -> Vec<GeneratedColumn> {
    serde_json::from_str::<Vec<GeneratedColumn>>(text).unwrap_or_default()
}

fn format_columns(cols: &[GeneratedColumn]) -> String {
    if cols.is_empty() {
        String::new()
    } else {
        serde_json::to_string(cols).unwrap_or_else(|_| "[]".to_string())
    }
}

fn parse_rows(text: &str) -> Vec<Map<String, Value>> {
    serde_json::from_str::<Vec<Map<String, Value>>>(text).unwrap_or_default()
}

fn format_rows(rows: &[Map<String, Value>]) -> String {
    if rows.is_empty() {
        String::new()
    } else {
        serde_json::to_string(rows).unwrap_or_else(|_| "[]".to_string())
    }
}

fn starter_values_columns() -> Vec<GeneratedColumn> {
    vec![
        GeneratedColumn {
            name: "id".to_string(),
            ty: Some("INTEGER".to_string()),
            expression: None,
        },
        GeneratedColumn {
            name: "label".to_string(),
            ty: Some("VARCHAR".to_string()),
            expression: None,
        },
    ]
}

fn starter_values_rows() -> Vec<Map<String, Value>> {
    let mut row = Map::new();
    row.insert("id".to_string(), Value::Number(Number::from(1)));
    row.insert("label".to_string(), Value::String("a".to_string()));
    vec![row]
}

fn switch_mode(draft: &mut Draft, mode: &'static str) {
    for key in ALL_MODE_KEYS {
        draft.set(key, String::new());
    }
    draft.set("mode", mode.to_string());
    match mode {
        "series" => {
            draft.set("start", "1".to_string());
            draft.set("stop", "10".to_string());
            draft.set("step", "1".to_string());
        }
        "dates" => {
            draft.set("start_date", "2026-01-01".to_string());
            draft.set("end_date", "2026-01-10".to_string());
            draft.set("interval", "1 day".to_string());
        }
        "repeat" => {
            draft.set("count", "10".to_string());
        }
        "values" => {
            draft.set("columns", format_columns(&starter_values_columns()));
            draft.set("rows", format_rows(&starter_values_rows()));
        }
        _ => {}
    }
}

fn scalar_to_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

fn prefers_string_scalar(ty: Option<&str>) -> bool {
    let Some(ty) = ty else {
        return false;
    };
    let upper = ty.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or_default().trim();
    matches!(
        base,
        "VARCHAR" | "TEXT" | "CHAR" | "STRING" | "DATE" | "TIMESTAMP" | "TIME" | "UUID"
    )
}

fn text_to_scalar(text: &str, ty: Option<&str>) -> Value {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    if prefers_string_scalar(ty) {
        return Value::String(text.to_string());
    }
    if trimmed.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if trimmed.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    if let Ok(i) = trimmed.parse::<i64>() {
        return Value::Number(Number::from(i));
    }
    if let Ok(f) = trimmed.parse::<f64>() {
        if let Some(n) = Number::from_f64(f) {
            return Value::Number(n);
        }
    }
    Value::String(text.to_string())
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("generate-rows");
    switch_mode(&mut draft, "series");
    Ok(draft)
}

fn draw_series(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "INTEGER RANGE");
    if let Some(next) = stepped_int_field(
        ui,
        cx,
        draft,
        &SteppedIntField {
            key: "start",
            id: "generate-rows-start",
            prefix: "Start",
            suffix: "",
            hint: "1",
            bounds: (-1_000_000_000, 1_000_000_000),
        },
    ) {
        draft.set("start", next);
        changed = true;
    }
    if let Some(next) = stepped_int_field(
        ui,
        cx,
        draft,
        &SteppedIntField {
            key: "stop",
            id: "generate-rows-stop",
            prefix: "Stop",
            suffix: "",
            hint: "10",
            bounds: (-1_000_000_000, 1_000_000_000),
        },
    ) {
        draft.set("stop", next);
        changed = true;
    }
    if let Some(next) = stepped_int_field(
        ui,
        cx,
        draft,
        &SteppedIntField {
            key: "step",
            id: "generate-rows-step",
            prefix: "Step",
            suffix: "",
            hint: "1",
            bounds: (-1_000_000, 1_000_000),
        },
    ) {
        draft.set("step", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "END BOUND");
    let inclusive = match draft.value("inclusive").map(str::trim) {
        Some("false") => "false",
        _ => "true",
    };
    if let Some(choice) = choice_row(ui, &INCLUSIVE_OPTIONS, inclusive) {
        draft.set(
            "inclusive",
            if choice == "false" {
                "false".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "OUTPUT COLUMN");
    if let Some(next) = text_field(
        ui,
        draft,
        "column",
        "generate-rows-column",
        "value (default)",
    ) {
        draft.set("column", next);
        changed = true;
    }
    changed
}

fn draw_dates(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "DATE OR TIMESTAMP RANGE");
    if let Some(next) = text_field(
        ui,
        draft,
        "start_date",
        "generate-rows-start-date",
        "YYYY-MM-DD or YYYY-MM-DD HH:MM:SS",
    ) {
        draft.set("start_date", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_2);
    if let Some(next) = text_field(
        ui,
        draft,
        "end_date",
        "generate-rows-end-date",
        "YYYY-MM-DD or YYYY-MM-DD HH:MM:SS",
    ) {
        draft.set("end_date", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "INTERVAL");
    let current_interval = draft.value("interval").unwrap_or("1 day").trim();
    if let Some(preset) = choice_row(ui, &INTERVAL_PRESETS, current_interval) {
        draft.set("interval", preset.to_string());
        changed = true;
    }
    if let Some(next) = text_field(
        ui,
        draft,
        "interval",
        "generate-rows-interval",
        "1 day, 15 minutes, 1 month",
    ) {
        draft.set("interval", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "END BOUND");
    let inclusive = match draft.value("inclusive").map(str::trim) {
        Some("false") => "false",
        _ => "true",
    };
    if let Some(choice) = choice_row(ui, &INCLUSIVE_OPTIONS, inclusive) {
        draft.set(
            "inclusive",
            if choice == "false" {
                "false".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "OUTPUT COLUMN");
    if let Some(next) = text_field(
        ui,
        draft,
        "column",
        "generate-rows-column",
        "date (default)",
    ) {
        draft.set("column", next);
        changed = true;
    }
    changed
}

fn draw_repeat(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "ROW COUNT AND SEED");
    if let Some(next) = stepped_int_field(
        ui,
        cx,
        draft,
        &SteppedIntField {
            key: "count",
            id: "generate-rows-count",
            prefix: "Rows",
            suffix: "",
            hint: "10",
            bounds: (0, 1_000_000),
        },
    ) {
        draft.set("count", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_2);
    if let Some(next) = text_field(
        ui,
        draft,
        "seed",
        "generate-rows-seed",
        "random seed -1.0 to 1.0 (optional)",
    ) {
        draft.set("seed", next);
        changed = true;
    }

    let mut columns = parse_columns(draft.value("columns").unwrap_or_default());
    if columns.is_empty() {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SINGLE COLUMN NAME");
        if let Some(next) = text_field(
            ui,
            draft,
            "column",
            "generate-rows-column",
            "row_number (default)",
        ) {
            draft.set("column", next);
            changed = true;
        }
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "EXPRESSION COLUMNS (OPTIONAL)");
    let mut cols_changed = false;
    let mut remove_at = None;
    if !columns.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("generate-rows-repeat-columns")
            .max_height(EDITOR_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, col) in columns.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        let mut name = col.name.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut name)
                                    .id(egui::Id::new(format!("generate-repeat-name-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("name")
                                    .desired_width(96.0),
                            )
                            .changed()
                        {
                            col.name = name;
                            cols_changed = true;
                        }
                        let mut ty = col.ty.clone().unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut ty)
                                    .id(egui::Id::new(format!("generate-repeat-type-{idx}")))
                                    .font(font.clone())
                                    .hint_text("type")
                                    .desired_width(72.0),
                            )
                            .changed()
                        {
                            col.ty = (!ty.trim().is_empty()).then_some(ty);
                            cols_changed = true;
                        }
                        if ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                        {
                            remove_at = Some(idx);
                        }
                    });
                    let mut expr = col.expression.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut expr)
                                .id(egui::Id::new(format!("generate-repeat-expr-{idx}")))
                                .font(font.clone())
                                .hint_text("SQL expression (e.g. row_number, random())")
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        col.expression = (!expr.trim().is_empty()).then_some(expr);
                        cols_changed = true;
                    }
                    ui.add_space(spacing::SPACE_2);
                }
            });
    }
    if let Some(idx) = remove_at {
        columns.remove(idx);
        cols_changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font))
        .clicked()
    {
        let existing: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        columns.push(GeneratedColumn {
            name: free_column_name("col", &existing),
            ty: None,
            expression: Some("row_number".to_string()),
        });
        draft.set("column", String::new());
        cols_changed = true;
    }
    if cols_changed {
        draft.set("columns", format_columns(&columns));
        changed = true;
    }
    changed
}

fn draw_values(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    let mut columns = parse_columns(draft.value("columns").unwrap_or_default());
    if columns.is_empty() {
        columns = starter_values_columns();
        changed = true;
    }
    let mut rows = parse_rows(draft.value("rows").unwrap_or_default());
    let mut cols_changed = changed;
    let mut rows_changed = false;

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "COLUMNS");
    let col_count = columns.len();
    let mut remove_col = None;
    let mut renames: Vec<(String, String)> = Vec::new();
    egui::ScrollArea::vertical()
        .id_salt("generate-rows-values-columns")
        .max_height(EDITOR_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, col) in columns.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("#{}", idx + 1))
                            .font(font.clone())
                            .color(muted),
                    );
                    let mut name = col.name.clone();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut name)
                                .id(egui::Id::new(format!("generate-values-col-name-{idx}")))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("name")
                                .desired_width(96.0),
                        )
                        .changed()
                    {
                        renames.push((col.name.clone(), name.clone()));
                        col.name = name;
                        cols_changed = true;
                    }
                    let mut ty = col.ty.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ty)
                                .id(egui::Id::new(format!("generate-values-col-type-{idx}")))
                                .font(font.clone())
                                .hint_text("type")
                                .desired_width(76.0),
                        )
                        .changed()
                    {
                        col.ty = (!ty.trim().is_empty()).then_some(ty);
                        cols_changed = true;
                    }
                    if col_count > 1
                        && ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                    {
                        remove_col = Some(idx);
                    }
                });
            }
        });

    for (old_name, new_name) in renames {
        for row in &mut rows {
            if let Some(val) = row.remove(&old_name) {
                row.insert(new_name.clone(), val);
                rows_changed = true;
            }
        }
    }
    if let Some(idx) = remove_col {
        for r in 0..rows.len() {
            for c in idx..columns.len() {
                ui.data_mut(|d| {
                    d.remove_temp::<String>(egui::Id::new(format!("generate-values-cell-{r}-{c}")));
                });
            }
        }
        let removed = columns.remove(idx);
        for row in &mut rows {
            if row.remove(&removed.name).is_some() {
                rows_changed = true;
            }
        }
        cols_changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font.clone()))
        .clicked()
    {
        let existing: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        columns.push(GeneratedColumn {
            name: free_column_name("col", &existing),
            ty: Some("VARCHAR".to_string()),
            expression: None,
        });
        cols_changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "ROWS (EMPTY FOR SCHEMA-ONLY TABLE)");
    let mut remove_row = None;
    if !rows.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("generate-rows-values-rows")
            .max_height(EDITOR_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (row_idx, row) in rows.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("Row {}", row_idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        if ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                        {
                            remove_row = Some(row_idx);
                        }
                    });
                    for (col_idx, col) in columns.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&col.name)
                                    .font(font.clone())
                                    .color(muted),
                            );
                            let cell_id =
                                egui::Id::new(format!("generate-values-cell-{row_idx}-{col_idx}"));
                            let mut cell = if ui.memory(|m| m.has_focus(cell_id)) {
                                ui.data(|d| {
                                    d.get_temp::<String>(cell_id)
                                        .unwrap_or_else(|| scalar_to_text(row.get(&col.name)))
                                })
                            } else {
                                ui.data_mut(|d| d.remove_temp::<String>(cell_id));
                                scalar_to_text(row.get(&col.name))
                            };
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut cell)
                                    .id(cell_id)
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("NULL")
                                    .desired_width(f32::INFINITY),
                            );
                            if resp.changed() {
                                ui.data_mut(|d| d.insert_temp(cell_id, cell.clone()));
                                row.insert(
                                    col.name.clone(),
                                    text_to_scalar(&cell, col.ty.as_deref()),
                                );
                                rows_changed = true;
                            } else if !resp.has_focus() {
                                ui.data_mut(|d| d.remove_temp::<String>(cell_id));
                            }
                        });
                    }
                    ui.add_space(spacing::SPACE_2);
                }
            });
    }
    if let Some(idx) = remove_row {
        for r in idx..rows.len() {
            for c in 0..columns.len() {
                ui.data_mut(|d| {
                    d.remove_temp::<String>(egui::Id::new(format!("generate-values-cell-{r}-{c}")));
                });
            }
        }
        rows.remove(idx);
        rows_changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add row").font(font))
        .clicked()
    {
        let mut row = Map::new();
        for col in &columns {
            row.insert(col.name.clone(), Value::Null);
        }
        rows.push(row);
        rows_changed = true;
    }

    if cols_changed {
        draft.set("columns", format_columns(&columns));
        changed = true;
    }
    if rows_changed {
        draft.set("rows", format_rows(&rows));
        changed = true;
    }
    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "generate-rows-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = match draft.value("mode").map(str::trim) {
            Some("dates") => "dates",
            Some("repeat") => "repeat",
            Some("values") => "values",
            _ => "series",
        };
        if let Some(next) = choice_row(ui, &MODES, mode) {
            switch_mode(draft, next);
            changed = true;
        }

        let current_mode = match draft.value("mode").map(str::trim) {
            Some("dates") => "dates",
            Some("repeat") => "repeat",
            Some("values") => "values",
            _ => "series",
        };
        let mode_changed = match current_mode {
            "dates" => draw_dates(draft, ui, cx),
            "repeat" => draw_repeat(draft, ui, cx),
            "values" => draw_values(draft, ui, cx),
            _ => draw_series(draft, ui, cx),
        };
        if mode_changed {
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Generates a new table in the Protocol without reading an existing table.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "generate-rows",
    verb: "generate-rows",
    stage: Stage::Connect,
    icon: "list",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "generated",
        from: By::Value("mode"),
        with_by: false,
    },
};

/// `generate-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "generate-rows".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    #[test]
    fn begin_seeds_series_one_to_ten_and_mode_switches_clear_other_args() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins without a cursor table");
        assert_eq!(draft.on, None);
        assert_eq!(draft.value("mode"), Some("series"));
        assert_eq!(draft.value("start"), Some("1"));
        assert_eq!(draft.value("stop"), Some("10"));

        switch_mode(&mut draft, "dates");
        assert_eq!(draft.value("start"), Some(""));
        assert_eq!(draft.value("start_date"), Some("2026-01-01"));
        assert_eq!(draft.value("interval"), Some("1 day"));

        switch_mode(&mut draft, "repeat");
        assert_eq!(draft.value("start_date"), Some(""));
        assert_eq!(draft.value("count"), Some("10"));

        switch_mode(&mut draft, "values");
        assert_eq!(draft.value("count"), Some(""));
        assert_eq!(parse_columns(draft.value("columns").unwrap()).len(), 2);
        assert_eq!(parse_rows(draft.value("rows").unwrap()).len(), 1);
    }

    #[test]
    fn text_to_scalar_respects_declared_string_types_and_parses_primitives() {
        assert_eq!(text_to_scalar("", None), Value::Null);
        assert_eq!(text_to_scalar("true", None), Value::Bool(true));
        assert_eq!(text_to_scalar("42", None), Value::Number(Number::from(42)));
        assert_eq!(
            text_to_scalar("0042", Some("VARCHAR")),
            Value::String("0042".to_string())
        );
        assert_eq!(
            text_to_scalar("2026-01-01", Some("DATE")),
            Value::String("2026-01-01".to_string())
        );
    }
}
