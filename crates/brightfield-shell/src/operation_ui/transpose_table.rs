//! `transpose-table` in the window: swap rows and columns, asked in a form in
//! the inspector's Operation section.
//!
//! It starts from `shift-x` on a cell, from "Transpose a table" on a column
//! header's menu, or from the palette. It opens using row-number headers so
//! duplicate cell values cannot refuse the initial preview, and defaults
//! `value_type` to `VARCHAR` when the table mixes incompatible column storage
//! types. Enter keeps the step (`<table>_transposed`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, free_column_name,
    is_numeric_storage, list_contains, note, parse_column_list, remove_from_list, scroll_form,
    text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::one_step::ColumnFacts;

/// The id of the form's `name_column` text field.
pub const NAME_COLUMN_FIELD: &str = "transpose-table-name-column";

/// The id of the form's `value_type` text field.
pub const VALUE_TYPE_FIELD: &str = "transpose-table-value-type";

const TYPE_CHOICES: [(&str, &str); 4] = [
    ("", "keep type"),
    ("VARCHAR", "VARCHAR"),
    ("DOUBLE", "DOUBLE"),
    ("BIGINT", "BIGINT"),
];

/// Coarse DuckDB storage family for checking whether transposing all columns
/// together requires an explicit common cast (`value_type: VARCHAR`).
fn storage_family(storage: &str) -> &'static str {
    if is_numeric_storage(storage) {
        return "numeric";
    }
    let upper = storage.trim().to_ascii_uppercase();
    let base = upper.split('(').next().unwrap_or_default().trim();
    match base {
        "VARCHAR" | "TEXT" | "STRING" | "CHAR" | "BPCHAR" => "text",
        "BOOLEAN" | "BOOL" => "boolean",
        "DATE" | "TIME" | "TIMESTAMP" | "TIMESTAMP_NS" | "TIMESTAMP_MS" | "TIMESTAMP_S"
        | "TIMESTAMPTZ" => "temporal",
        _ => "other",
    }
}

/// Whether `facts` carries columns from more than one coarse storage family.
fn has_mixed_storage(facts: &[ColumnFacts]) -> bool {
    let mut first: Option<&'static str> = None;
    for col in facts {
        if col.storage.trim().is_empty() {
            continue;
        }
        let family = storage_family(&col.storage);
        match first {
            None => first = Some(family),
            Some(prev) if prev != family => return true,
            Some(_) => {}
        }
    }
    false
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("transpose-table")
        )
    })?;
    let mut draft = Draft::empty("transpose-table");
    draft.on = Some(table.to_string());
    if has_mixed_storage(b.facts) {
        draft.set("value_type", "VARCHAR".to_string());
    }
    if list_contains(b.columns, "column") {
        draft.set("name_column", free_column_name("column", b.columns));
    }
    Ok(draft)
}

/// Set `header_column` (or clear it for row numbers) and drop that column from
/// `columns` so the two arguments stay disjoint as `arc` requires.
fn set_header_column(draft: &mut Draft, header: Option<String>) {
    match header {
        Some(col) => {
            let cols = draft.value("columns").unwrap_or_default().to_string();
            let trimmed = remove_from_list(&cols, &col);
            if trimmed != cols {
                draft.set("columns", trimmed);
            }
            draft.set("header_column", col);
        }
        None => draft.set("header_column", String::new()),
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "transpose-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "HEADER COLUMN");
        let header = draft
            .value("header_column")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        if let Some(picked) = column_single_select(
            ui,
            cx,
            "transpose-table-header",
            cx.begin.columns,
            header.as_deref(),
            Some("(row numbers)"),
        ) {
            set_header_column(draft, picked);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS TO TRANSPOSE");
        note(ui, cx, "Leave empty to transpose all other columns.");
        let header_now = draft
            .value("header_column")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        let available: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| {
                header_now
                    .as_deref()
                    .is_none_or(|h| !h.eq_ignore_ascii_case(c))
            })
            .cloned()
            .collect();
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "transpose-table-columns", &available, &selected)
        {
            let before = draft.value("columns").unwrap_or_default().to_string();
            let next = toggle_in_table_order(&before, &col, &available);
            draft.set("columns", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NAME COLUMN");
        if let Some(text) = text_field(ui, draft, "name_column", NAME_COLUMN_FIELD, "column") {
            draft.set("name_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CAST VALUES TO");
        let current_type = draft.value("value_type").unwrap_or_default().trim();
        if let Some(chosen) = choice_row(ui, &TYPE_CHOICES, current_type) {
            draft.set("value_type", chosen.to_string());
            changed = true;
        }
        ui.add_space(spacing::SPACE_2);
        if let Some(text) = text_field(
            ui,
            draft,
            "value_type",
            VALUE_TYPE_FIELD,
            "optional DuckDB type, e.g. VARCHAR",
        ) {
            draft.set("value_type", text);
            changed = true;
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "transpose-table",
    verb: "transpose-table",
    stage: Stage::Shape,
    icon: "arrows-sort",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "transposed",
        from: By::Nothing,
        with_by: false,
    },
};

/// `transpose-table`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::test_fact;
    use super::*;

    #[test]
    fn mixed_storage_triggers_varchar_default_while_uniform_keeps_types() {
        assert!(!has_mixed_storage(&[
            test_fact("a", "BIGINT"),
            test_fact("b", "DOUBLE"),
        ]));
        assert!(has_mixed_storage(&[
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
        ]));
    }

    #[test]
    fn setting_header_column_removes_it_from_columns() {
        let mut draft = Draft::empty("transpose-table");
        draft.set("columns", "city, house_age".to_string());
        set_header_column(&mut draft, Some("city".to_string()));
        assert_eq!(draft.value("header_column"), Some("city"));
        assert_eq!(draft.value("columns"), Some("house_age"));
    }
}
