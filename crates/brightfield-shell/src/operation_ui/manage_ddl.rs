//! `manage-ddl` in the window: create, alter, truncate, drop, or index tables
//! and views, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-t` in the grid, from the Shape ribbon tab, from the Data
//! menu, or from the palette. When a table is in front it opens on
//! `create_view` reading that table so the preview renders at once; otherwise
//! it opens on `create_table` with a starter `id INTEGER` column. Previews run
//! in a rolled-back transaction on the warm connection when it holds the
//! referenced tables, or on an isolated connection otherwise, leaving the
//! persistent preview state untouched.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{
    caption, choice_row, column_checklist, column_single_select, format_column_list,
    free_column_name, note, parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::protocol::ui_font;

/// Maximum height of scrollable column editors in `create_table` so controls
/// below stay in reach at narrow viewports.
const COLUMNS_LIST_MAX_HEIGHT: f32 = 180.0;

const ACTIONS: [(&str, &str); 8] = [
    ("create_table", "create table"),
    ("create_view", "create view"),
    ("alter_table", "alter table"),
    ("truncate_table", "truncate table"),
    ("drop_table", "drop table"),
    ("drop_view", "drop view"),
    ("create_index", "create index"),
    ("drop_index", "drop index"),
];

const ALTER_ACTIONS: [(&str, &str); 10] = [
    ("add_column", "add column"),
    ("drop_column", "drop column"),
    ("rename_column", "rename column"),
    ("alter_column_type", "change type"),
    ("set_not_null", "set NOT NULL"),
    ("drop_not_null", "drop NOT NULL"),
    ("set_default", "set default"),
    ("drop_default", "drop default"),
    ("rename_table", "rename table"),
    ("add_primary_key", "add primary key"),
];

const CREATE_MODES: [(&str, &str); 3] = [
    ("replace", "or replace"),
    ("if_not_exists", "if not exists"),
    ("strict", "fail if exists"),
];

const IF_NOT_EXISTS_OPTIONS: [(&str, &str); 2] = [("false", "strict"), ("true", "IF NOT EXISTS")];
const IF_EXISTS_OPTIONS: [(&str, &str); 2] = [("false", "strict"), ("true", "IF EXISTS")];
const CASCADE_OPTIONS: [(&str, &str); 2] = [("false", "restrict"), ("true", "CASCADE")];
const UNIQUE_OPTIONS: [(&str, &str); 2] = [("false", "standard index"), ("true", "UNIQUE index")];

const ALL_ACTION_KEYS: [&str; 18] = [
    "target",
    "source",
    "columns",
    "primary_key",
    "select",
    "where",
    "alter_action",
    "column",
    "column_type",
    "new_name",
    "default",
    "index_name",
    "index_columns",
    "unique",
    "or_replace",
    "if_not_exists",
    "if_exists",
    "cascade",
];

const ALTER_SUB_KEYS: [&str; 7] = [
    "column",
    "column_type",
    "new_name",
    "default",
    "primary_key",
    "if_not_exists",
    "if_exists",
];

/// One column definition in `manage-ddl`'s `columns` JSON array (`create_table`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct TableColumn {
    name: String,
    #[serde(rename = "type")]
    ty: String,
    #[serde(default, skip_serializing_if = "is_false")]
    not_null: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    unique: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
}

const fn is_false(value: &bool) -> bool {
    !*value
}

fn parse_table_columns(text: &str) -> Vec<TableColumn> {
    serde_json::from_str::<Vec<TableColumn>>(text).unwrap_or_default()
}

fn format_table_columns(cols: &[TableColumn]) -> String {
    serde_json::to_string(cols).unwrap_or_else(|_| "[]".to_string())
}

fn starter_table_columns() -> Vec<TableColumn> {
    vec![TableColumn {
        name: "id".to_string(),
        ty: "INTEGER".to_string(),
        not_null: false,
        unique: false,
        default: None,
    }]
}

fn first_column(b: &Begin<'_>) -> Option<String> {
    b.column
        .map(str::to_string)
        .or_else(|| b.columns.first().cloned())
}

fn switch_alter_action(draft: &mut Draft, alter_action: &'static str, b: &Begin<'_>) {
    for key in ALTER_SUB_KEYS {
        draft.set(key, String::new());
    }
    draft.set("alter_action", alter_action.to_string());
    match alter_action {
        "add_column" => {
            draft.set("column", free_column_name("new_column", b.columns));
            draft.set("column_type", "VARCHAR".to_string());
        }
        "drop_column" | "set_not_null" | "drop_not_null" | "drop_default" => {
            if let Some(col) = first_column(b) {
                draft.set("column", col);
            }
        }
        "rename_column" => {
            if let Some(col) = first_column(b) {
                draft.set(
                    "new_name",
                    free_column_name(&format!("{col}_renamed"), b.columns),
                );
                draft.set("column", col);
            }
        }
        "alter_column_type" => {
            if let Some(col) = first_column(b) {
                draft.set("column", col);
            }
            draft.set("column_type", "VARCHAR".to_string());
        }
        "set_default" => {
            if let Some(col) = first_column(b) {
                draft.set("column", col);
            }
            draft.set("default", "0".to_string());
        }
        "rename_table" => {
            let base = draft
                .value("target")
                .filter(|t| !t.trim().is_empty())
                .or(b.table)
                .unwrap_or("table");
            draft.set("new_name", format!("{base}_renamed"));
        }
        "add_primary_key" => {
            if let Some(col) = first_column(b) {
                draft.set("primary_key", format_column_list(&[col]));
            }
        }
        _ => {}
    }
}

fn switch_action(draft: &mut Draft, action: &'static str, b: &Begin<'_>) {
    for key in ALL_ACTION_KEYS {
        draft.set(key, String::new());
    }
    draft.set("action", action.to_string());
    match action {
        "create_table" => {
            draft.set("columns", format_table_columns(&starter_table_columns()));
        }
        "create_view" => {
            if let Some(table) = b.table {
                draft.set("source", table.to_string());
            }
        }
        "alter_table" => {
            if let Some(table) = b.table {
                draft.set("target", table.to_string());
            }
            switch_alter_action(draft, "add_column", b);
        }
        "truncate_table" | "drop_table" | "drop_view" => {
            if let Some(table) = b.table {
                draft.set("target", table.to_string());
            }
        }
        "create_index" => {
            if let Some(table) = b.table {
                draft.set("target", table.to_string());
                draft.set("index_name", format!("idx_{table}"));
            } else {
                draft.set("index_name", "idx_table".to_string());
            }
            if let Some(col) = first_column(b) {
                draft.set("index_columns", format_column_list(&[col]));
            }
        }
        "drop_index" => {
            if let Some(table) = b.table {
                draft.set("target", table.to_string());
                draft.set("index_name", format!("idx_{table}"));
            } else {
                draft.set("index_name", "idx_table".to_string());
            }
        }
        _ => {}
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("manage-ddl");
    if b.table.is_some() {
        switch_action(&mut draft, "create_view", b);
    } else {
        switch_action(&mut draft, "create_table", b);
    }
    Ok(draft)
}

fn create_mode_of(draft: &Draft) -> &'static str {
    if draft.value("if_not_exists").map(str::trim) == Some("true") {
        "if_not_exists"
    } else if draft.value("or_replace").map(str::trim) == Some("false") {
        "strict"
    } else {
        "replace"
    }
}

fn draw_create_mode(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "IF ALREADY EXISTS");
    let current = create_mode_of(draft);
    if let Some(choice) = choice_row(ui, &CREATE_MODES, current) {
        match choice {
            "if_not_exists" => {
                draft.set("or_replace", String::new());
                draft.set("if_not_exists", "true".to_string());
            }
            "strict" => {
                draft.set("if_not_exists", String::new());
                draft.set("or_replace", "false".to_string());
            }
            _ => {
                draft.set("or_replace", String::new());
                draft.set("if_not_exists", String::new());
            }
        }
        return true;
    }
    false
}

fn draw_create_table(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "TABLE NAME (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "target",
        "manage-ddl-target",
        "defaults to step name",
    ) {
        draft.set("target", next);
        changed = true;
    }

    if draw_create_mode(draft, ui, cx) {
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "COLUMNS");
    let mut cols = parse_table_columns(draft.value("columns").unwrap_or_default());
    if cols.is_empty() {
        cols = starter_table_columns();
        changed = true;
    }
    let mut cols_changed = changed;
    let mut remove_at = None;
    let count = cols.len();
    egui::ScrollArea::vertical()
        .id_salt("manage-ddl-create-table-columns")
        .max_height(COLUMNS_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, col) in cols.iter_mut().enumerate() {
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
                                .id(egui::Id::new(format!("manage-ddl-col-name-{idx}")))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("name")
                                .desired_width(92.0),
                        )
                        .changed()
                    {
                        col.name = name;
                        cols_changed = true;
                    }
                    let mut ty = col.ty.clone();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ty)
                                .id(egui::Id::new(format!("manage-ddl-col-type-{idx}")))
                                .font(font.clone())
                                .hint_text("VARCHAR")
                                .desired_width(76.0),
                        )
                        .changed()
                    {
                        col.ty = ty;
                        cols_changed = true;
                    }
                    if count > 1
                        && ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                    {
                        remove_at = Some(idx);
                    }
                });
                ui.horizontal(|ui| {
                    if chrome::selectable_row(
                        ui,
                        col.not_null,
                        egui::RichText::new("NOT NULL").font(font.clone()),
                    )
                    .clicked()
                    {
                        col.not_null = !col.not_null;
                        cols_changed = true;
                    }
                    if chrome::selectable_row(
                        ui,
                        col.unique,
                        egui::RichText::new("UNIQUE").font(font.clone()),
                    )
                    .clicked()
                    {
                        col.unique = !col.unique;
                        cols_changed = true;
                    }
                });
                let mut def = col.default.clone().unwrap_or_default();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut def)
                            .id(egui::Id::new(format!("manage-ddl-col-default-{idx}")))
                            .font(font.clone())
                            .hint_text("default SQL expression (optional)")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    col.default = (!def.trim().is_empty()).then_some(def);
                    cols_changed = true;
                }
                ui.add_space(spacing::SPACE_2);
            }
        });
    if let Some(idx) = remove_at {
        cols.remove(idx);
        cols_changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font))
        .clicked()
    {
        let existing: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();
        cols.push(TableColumn {
            name: free_column_name("col", &existing),
            ty: "VARCHAR".to_string(),
            not_null: false,
            unique: false,
            default: None,
        });
        cols_changed = true;
    }
    if cols_changed {
        draft.set("columns", format_table_columns(&cols));
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "PRIMARY KEY (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "primary_key",
        "manage-ddl-primary-key",
        "comma-separated column names",
    ) {
        draft.set("primary_key", next);
        changed = true;
    }

    changed
}

fn draw_create_view(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "SOURCE TABLE");
    if let Some(next) = text_field(
        ui,
        draft,
        "source",
        "manage-ddl-source",
        "existing table or view",
    ) {
        draft.set("source", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "VIEW NAME (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "target",
        "manage-ddl-target",
        "defaults to step name",
    ) {
        draft.set("target", next);
        changed = true;
    }

    if draw_create_mode(draft, ui, cx) {
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "PROJECTED COLUMNS (OMIT FOR ALL)");
    let source_is_front = cx.begin.table.is_some_and(|t| {
        draft
            .value("source")
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(t))
    });
    if source_is_front && !cx.begin.columns.is_empty() {
        let selected = parse_column_list(draft.value("select").unwrap_or_default());
        if let Some(clicked) = column_checklist(
            ui,
            cx,
            "manage-ddl-select-cols",
            cx.begin.columns,
            &selected,
        ) {
            let next = toggle_in_pick_order(draft.value("select").unwrap_or_default(), &clicked);
            draft.set("select", next);
            changed = true;
        }
    }
    if let Some(next) = text_field(
        ui,
        draft,
        "select",
        "manage-ddl-select",
        "all columns (*) when blank",
    ) {
        draft.set("select", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "WHERE FILTER (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "where",
        "manage-ddl-where",
        "SQL condition (e.g. amount > 0)",
    ) {
        draft.set("where", next);
        changed = true;
    }

    changed
}

fn draw_alter_table(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "TARGET TABLE");
    if let Some(next) = text_field(ui, draft, "target", "manage-ddl-target", "table to alter") {
        draft.set("target", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "ALTER ACTION");
    let alter = draft.value("alter_action").unwrap_or("add_column").trim();
    if let Some(next) = choice_row(ui, &ALTER_ACTIONS, alter) {
        switch_alter_action(draft, next, cx.begin);
        changed = true;
    }

    let alter = draft
        .value("alter_action")
        .unwrap_or("add_column")
        .trim()
        .to_string();
    let target_is_front = cx.begin.table.is_some_and(|t| {
        draft
            .value("target")
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(t))
    });

    match alter.as_str() {
        "add_column" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "NEW COLUMN");
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(
                ui,
                draft,
                "column_type",
                "manage-ddl-column-type",
                "DuckDB type (e.g. VARCHAR, INTEGER)",
            ) {
                draft.set("column_type", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(
                ui,
                draft,
                "default",
                "manage-ddl-default",
                "default SQL expression (optional)",
            ) {
                draft.set("default", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            let ine = match draft.value("if_not_exists").map(str::trim) {
                Some("true") => "true",
                _ => "false",
            };
            if let Some(choice) = choice_row(ui, &IF_NOT_EXISTS_OPTIONS, ine) {
                draft.set(
                    "if_not_exists",
                    if choice == "true" {
                        "true".to_string()
                    } else {
                        String::new()
                    },
                );
                changed = true;
            }
        }
        "drop_column" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COLUMN TO DROP");
            if target_is_front && !cx.begin.columns.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "manage-ddl-alter-col",
                    cx.begin.columns,
                    draft.value("column"),
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
            }
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            let ie = match draft.value("if_exists").map(str::trim) {
                Some("true") => "true",
                _ => "false",
            };
            if let Some(choice) = choice_row(ui, &IF_EXISTS_OPTIONS, ie) {
                draft.set(
                    "if_exists",
                    if choice == "true" {
                        "true".to_string()
                    } else {
                        String::new()
                    },
                );
                changed = true;
            }
        }
        "rename_column" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COLUMN AND NEW NAME");
            if target_is_front && !cx.begin.columns.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "manage-ddl-alter-col",
                    cx.begin.columns,
                    draft.value("column"),
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
            }
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(ui, draft, "new_name", "manage-ddl-new-name", "new name")
            {
                draft.set("new_name", next);
                changed = true;
            }
        }
        "alter_column_type" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COLUMN AND NEW TYPE");
            if target_is_front && !cx.begin.columns.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "manage-ddl-alter-col",
                    cx.begin.columns,
                    draft.value("column"),
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
            }
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(
                ui,
                draft,
                "column_type",
                "manage-ddl-column-type",
                "DuckDB type",
            ) {
                draft.set("column_type", next);
                changed = true;
            }
        }
        "set_not_null" | "drop_not_null" | "drop_default" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COLUMN");
            if target_is_front && !cx.begin.columns.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "manage-ddl-alter-col",
                    cx.begin.columns,
                    draft.value("column"),
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
            }
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
        }
        "set_default" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COLUMN AND DEFAULT");
            if target_is_front && !cx.begin.columns.is_empty() {
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "manage-ddl-alter-col",
                    cx.begin.columns,
                    draft.value("column"),
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
            }
            if let Some(next) = text_field(ui, draft, "column", "manage-ddl-column", "column name")
            {
                draft.set("column", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(
                ui,
                draft,
                "default",
                "manage-ddl-default",
                "default SQL expression",
            ) {
                draft.set("default", next);
                changed = true;
            }
        }
        "rename_table" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "NEW TABLE NAME");
            if let Some(next) = text_field(
                ui,
                draft,
                "new_name",
                "manage-ddl-new-name",
                "new table name",
            ) {
                draft.set("new_name", next);
                changed = true;
            }
        }
        "add_primary_key" => {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "PRIMARY KEY COLUMNS");
            if target_is_front && !cx.begin.columns.is_empty() {
                let selected = parse_column_list(draft.value("primary_key").unwrap_or_default());
                if let Some(clicked) =
                    column_checklist(ui, cx, "manage-ddl-pk-cols", cx.begin.columns, &selected)
                {
                    let next = toggle_in_pick_order(
                        draft.value("primary_key").unwrap_or_default(),
                        &clicked,
                    );
                    draft.set("primary_key", next);
                    changed = true;
                }
            }
            if let Some(next) = text_field(
                ui,
                draft,
                "primary_key",
                "manage-ddl-primary-key",
                "comma-separated column names",
            ) {
                draft.set("primary_key", next);
                changed = true;
            }
        }
        _ => {}
    }

    changed
}

fn draw_drop_relation(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>, kind: &str) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, kind);
    if let Some(next) = text_field(ui, draft, "target", "manage-ddl-target", "relation name") {
        draft.set("target", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "OPTIONS");
    let ie = match draft.value("if_exists").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &IF_EXISTS_OPTIONS, ie) {
        draft.set(
            "if_exists",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }
    let cascade = match draft.value("cascade").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &CASCADE_OPTIONS, cascade) {
        draft.set(
            "cascade",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }
    changed
}

fn draw_create_index(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "TABLE AND INDEX NAME");
    if let Some(next) = text_field(ui, draft, "target", "manage-ddl-target", "table to index") {
        draft.set("target", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_2);
    if let Some(next) = text_field(
        ui,
        draft,
        "index_name",
        "manage-ddl-index-name",
        "index name",
    ) {
        draft.set("index_name", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "INDEXED COLUMNS");
    let target_is_front = cx.begin.table.is_some_and(|t| {
        draft
            .value("target")
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(t))
    });
    if target_is_front && !cx.begin.columns.is_empty() {
        let selected = parse_column_list(draft.value("index_columns").unwrap_or_default());
        if let Some(clicked) =
            column_checklist(ui, cx, "manage-ddl-index-cols", cx.begin.columns, &selected)
        {
            let next =
                toggle_in_pick_order(draft.value("index_columns").unwrap_or_default(), &clicked);
            draft.set("index_columns", next);
            changed = true;
        }
    }
    if let Some(next) = text_field(
        ui,
        draft,
        "index_columns",
        "manage-ddl-index-columns",
        "comma-separated column names",
    ) {
        draft.set("index_columns", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "OPTIONS");
    let unique = match draft.value("unique").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &UNIQUE_OPTIONS, unique) {
        draft.set(
            "unique",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }
    let ine = match draft.value("if_not_exists").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &IF_NOT_EXISTS_OPTIONS, ine) {
        draft.set(
            "if_not_exists",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }
    changed
}

fn draw_drop_index(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "INDEX NAME");
    if let Some(next) = text_field(
        ui,
        draft,
        "index_name",
        "manage-ddl-index-name",
        "index name to drop",
    ) {
        draft.set("index_name", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "LINKED TABLE (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "target",
        "manage-ddl-target",
        "optional table dependency",
    ) {
        draft.set("target", next);
        changed = true;
    }
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "OPTIONS");
    let ie = match draft.value("if_exists").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &IF_EXISTS_OPTIONS, ie) {
        draft.set(
            "if_exists",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }
    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "manage-ddl-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DDL ACTION");
        let action = draft.value("action").unwrap_or("create_view").trim();
        if let Some(next) = choice_row(ui, &ACTIONS, action) {
            switch_action(draft, next, cx.begin);
            changed = true;
        }

        let current_action = draft
            .value("action")
            .unwrap_or("create_view")
            .trim()
            .to_string();
        let body_changed = match current_action.as_str() {
            "create_table" => draw_create_table(draft, ui, cx),
            "create_view" => draw_create_view(draft, ui, cx),
            "alter_table" => draw_alter_table(draft, ui, cx),
            "truncate_table" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "TABLE TO TRUNCATE");
                if let Some(next) = text_field(
                    ui,
                    draft,
                    "target",
                    "manage-ddl-target",
                    "table to truncate",
                ) {
                    draft.set("target", next);
                    true
                } else {
                    false
                }
            }
            "drop_table" => draw_drop_relation(draft, ui, cx, "TABLE TO DROP"),
            "drop_view" => draw_drop_relation(draft, ui, cx, "VIEW TO DROP"),
            "create_index" => draw_create_index(draft, ui, cx),
            "drop_index" => draw_drop_index(draft, ui, cx),
            _ => false,
        };
        if body_changed {
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Previews roll back without modifying saved tables. Run applies the step.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "manage-ddl",
    verb: "manage-ddl",
    stage: Stage::Shape,
    icon: "schema",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "ddl",
        from: By::Value("action"),
        with_by: false,
    },
};

/// `manage-ddl`'s slot.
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
            long_name: "manage-ddl".to_string(),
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
    fn begin_opens_on_create_view_with_table_and_create_table_without_one() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["city".to_string(), "house_age".to_string()];

        let with_table = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with table");
        assert_eq!(with_table.on, None);
        assert_eq!(with_table.value("action"), Some("create_view"));
        assert_eq!(with_table.value("source"), Some("housing"));

        let without_table = begin(&Begin {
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
        .expect("begins without table");
        assert_eq!(without_table.value("action"), Some("create_table"));
        assert_eq!(
            parse_table_columns(without_table.value("columns").unwrap()).len(),
            1
        );
    }

    #[test]
    fn switching_actions_and_alter_actions_clears_incompatible_arguments() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };

        let mut draft = begin(&b).expect("begins");
        draft.set("where", "house_age > 10".to_string());

        switch_action(&mut draft, "alter_table", &b);
        assert_eq!(draft.value("source"), Some(""));
        assert_eq!(draft.value("where"), Some(""));
        assert_eq!(draft.value("target"), Some("housing"));
        assert_eq!(draft.value("alter_action"), Some("add_column"));
        assert_eq!(draft.value("column_type"), Some("VARCHAR"));

        switch_alter_action(&mut draft, "drop_column", &b);
        assert_eq!(draft.value("column_type"), Some(""));
        assert_eq!(draft.value("column"), Some("city"));

        switch_action(&mut draft, "drop_table", &b);
        assert_eq!(draft.value("alter_action"), Some(""));
        assert_eq!(draft.value("column"), Some(""));
        assert_eq!(draft.value("target"), Some("housing"));
    }
}
