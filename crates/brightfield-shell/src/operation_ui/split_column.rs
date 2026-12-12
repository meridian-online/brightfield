//! `split-column` in the window: split one column into several columns by
//! delimiter or character position, or into a list column, asked in a form in
//! the inspector's Operation section.
//!
//! It starts from `shift-d` on a cell, from "Split a column" on a column
//! header's menu, or from the palette. It opens in `delimiter` mode on the
//! cursor's column splitting on `,` into two free output names
//! (`<column>_1`, `<column>_2`), so the preview renders at once and Enter
//! keeps the step (`<table>_split_<column>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, format_column_list, free_column_name, note,
    parse_column_list, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 3] = [
    ("delimiter", "delimiter"),
    ("position", "position"),
    ("list", "list"),
];

const KEEP_OPTIONS: [(&str, &str); 2] = [("true", "keep source"), ("false", "drop source")];

/// The id of the form's `delimiter` text field.
pub const DELIMITER_FIELD: &str = "split-column-delimiter";

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "split-column-into";

/// The id of the form's `widths` text field.
pub const WIDTHS_FIELD: &str = "split-column-widths";

/// The id of the form's `starts` text field.
pub const STARTS_FIELD: &str = "split-column-starts";

fn default_two_into(column: &str, existing: &[String]) -> Vec<String> {
    let first = free_column_name(&format!("{column}_1"), existing);
    let mut taken = existing.to_vec();
    taken.push(first.clone());
    let second = free_column_name(&format!("{column}_2"), &taken);
    vec![first, second]
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("split-column")))?;
    let into = default_two_into(column, b.columns);
    let mut draft = Draft::empty("split-column");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    draft.set("delimiter", ",".to_string());
    draft.set("into", format_column_list(&into));
    Ok(draft)
}

/// Switch `mode`, clearing mode-forbidden arguments and seeding valid defaults
/// so the live preview recovers immediately.
fn set_mode(draft: &mut Draft, mode: &str, existing: &[String]) {
    let column = draft.value("column").unwrap_or("col").to_string();
    if mode == "delimiter" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    let mut into = parse_column_list(draft.value("into").unwrap_or_default());
    match mode {
        "delimiter" => {
            draft.set("widths", String::new());
            draft.set("starts", String::new());
            if draft.value("delimiter").is_none_or(|d| d.trim().is_empty()) {
                draft.set("delimiter", ",".to_string());
            }
            if into.is_empty() {
                into = default_two_into(&column, existing);
                draft.set("into", format_column_list(&into));
            }
        }
        "position" => {
            draft.set("delimiter", String::new());
            if into.is_empty() {
                into = default_two_into(&column, existing);
                draft.set("into", format_column_list(&into));
            }
            let widths_count = draft
                .value("widths")
                .unwrap_or_default()
                .split(',')
                .filter(|s| !s.trim().is_empty())
                .count();
            if widths_count != into.len() {
                let widths = vec!["4"; into.len()].join(", ");
                draft.set("widths", widths);
            }
        }
        "list" => {
            draft.set("widths", String::new());
            draft.set("starts", String::new());
            if draft.value("delimiter").is_none_or(|d| d.trim().is_empty()) {
                draft.set("delimiter", ",".to_string());
            }
            let target = into
                .into_iter()
                .next()
                .unwrap_or_else(|| free_column_name(&format!("{column}_parts"), existing));
            draft.set("into", format_column_list(&[target]));
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "split-column-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("delimiter")
            .to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen, cx.begin.columns);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SOURCE COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "split-column-source",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        let mode_now = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("delimiter")
            .to_string();
        if mode_now == "position" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "WIDTHS");
            if let Some(text) = text_field(ui, draft, "widths", WIDTHS_FIELD, "e.g. 4, 2, 2") {
                draft.set("widths", text);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "STARTS (OPTIONAL)");
            if let Some(text) =
                text_field(ui, draft, "starts", STARTS_FIELD, "optional 1-based starts")
            {
                draft.set("starts", text);
                changed = true;
            }
        } else {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "DELIMITER");
            if let Some(text) =
                text_field(ui, draft, "delimiter", DELIMITER_FIELD, "e.g. , or - or |")
            {
                draft.set("delimiter", text);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT COLUMNS");
        let hint = if mode_now == "list" {
            "one list column name"
        } else {
            "comma-separated names, e.g. part_1, part_2"
        };
        if let Some(text) = text_field(ui, draft, "into", INTO_FIELD, hint) {
            draft.set("into", text);
            changed = true;
        }
        if mode_now == "list" {
            note(ui, cx, "List mode writes one list column.");
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "KEEP SOURCE");
        let keep = match draft.value("keep_source").map(str::trim) {
            Some("false") => "false",
            _ => "true",
        };
        if let Some(choice) = choice_row(ui, &KEEP_OPTIONS, keep) {
            if choice == "true" {
                draft.set("keep_source", String::new());
            } else {
                draft.set("keep_source", "false".to_string());
            }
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
    long_name: "split-column",
    verb: "split-column",
    stage: Stage::Shape,
    icon: "layout-columns",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "split",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `split-column`'s slot.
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
            long_name: "split-column".to_string(),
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
    fn mode_switches_clear_forbidden_args_and_keep_valid_defaults() {
        let cols: Vec<String> = ["city", "city_1", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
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
        .expect("begins");
        assert_eq!(draft.value("column"), Some("city"));
        assert_eq!(draft.value("delimiter"), Some(","));
        assert_eq!(draft.value("into"), Some("city_1_2, city_2"));

        set_mode(&mut draft, "position", &cols);
        assert_eq!(draft.value("mode"), Some("position"));
        assert_eq!(draft.value("delimiter"), Some(""));
        assert_eq!(draft.value("widths"), Some("4, 4"));

        set_mode(&mut draft, "list", &cols);
        assert_eq!(draft.value("mode"), Some("list"));
        assert_eq!(draft.value("widths"), Some(""));
        assert_eq!(draft.value("delimiter"), Some(","));
        assert_eq!(draft.value("into"), Some("city_1_2"));
    }
}
