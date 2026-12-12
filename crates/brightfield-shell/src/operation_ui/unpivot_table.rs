//! `unpivot-table` in the window: melt chosen columns into name and value rows
//! using DuckDB `UNPIVOT`, asked in a form in the inspector's Operation
//! section.
//!
//! It starts from `shift-m` on a cell, from "Unpivot a table" on a column
//! header's menu, or from the palette. It opens melting the cursor's column,
//! picking clash-free `name_column` and `value_column` defaults when the table
//! already holds `name` or `value`, so the preview renders at once and Enter
//! keeps the step (`<table>_unpivoted`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, free_column_name, list_contains,
    parse_column_list, scroll_form, text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `name_column` text field.
pub const NAME_COLUMN_FIELD: &str = "unpivot-table-name-column";

/// The id of the form's `value_column` text field.
pub const VALUE_COLUMN_FIELD: &str = "unpivot-table-value-column";

const NULL_CHOICES: [(&str, &str); 2] = [("exclude", "exclude"), ("include", "include")];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("unpivot-table")))?;
    let mut draft = Draft::empty("unpivot-table");
    draft.on = b.table.map(str::to_string);
    draft.set("columns", format_column_list(&[column.to_string()]));
    let kept_others: Vec<String> = b
        .columns
        .iter()
        .filter(|c| !c.eq_ignore_ascii_case(column))
        .cloned()
        .collect();
    if list_contains(&kept_others, "name") {
        draft.set("name_column", free_column_name("name", &kept_others));
    }
    if list_contains(&kept_others, "value") {
        draft.set("value_column", free_column_name("value", &kept_others));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "unpivot-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS TO MELT");
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "unpivot-table-columns", cx.begin.columns, &selected)
        {
            let before = draft.value("columns").unwrap_or_default().to_string();
            let next = toggle_in_table_order(&before, &col, cx.begin.columns);
            draft.set("columns", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NAME COLUMN");
        if let Some(text) = text_field(ui, draft, "name_column", NAME_COLUMN_FIELD, "name") {
            draft.set("name_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "VALUE COLUMN");
        if let Some(text) = text_field(ui, draft, "value_column", VALUE_COLUMN_FIELD, "value") {
            draft.set("value_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NULL VALUES");
        let nulls = draft
            .value("nulls")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("exclude");
        if let Some(chosen) = choice_row(ui, &NULL_CHOICES, nulls) {
            draft.set("nulls", chosen.to_string());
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
    long_name: "unpivot-table",
    verb: "unpivot-table",
    stage: Stage::Shape,
    icon: "layout-columns",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "unpivoted",
        from: By::Nothing,
        with_by: false,
    },
};

/// `unpivot-table`'s slot.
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
            long_name: "unpivot-table".to_string(),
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
    fn begin_picks_clash_free_output_names_when_table_holds_name_or_value() {
        let cols: Vec<String> = ["name", "value", "score"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("t"),
            column: Some("score"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("columns"), Some("score"));
        assert_eq!(draft.value("name_column"), Some("name_2"));
        assert_eq!(draft.value("value_column"), Some("value_2"));
    }
}
