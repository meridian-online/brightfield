//! `encode-column` in the window: turn categorical values into 0/1 indicators,
//! integer codes, or target means, or collapse indicators back into one
//! column, asked in a form in the inspector's Operation section.
//!
//! It starts from `e` on a cell, from "Encode categories as numbers" on
//! a column header's menu, or from the palette. It opens in `one_hot` mode on
//! the cursor's column, so the preview renders at once and Enter keeps the
//! step (`<table>_encoded_<column>`, or `<table>_encoded` in `collapse` mode).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, format_column_list,
    free_column_name, is_numeric_column, note, parse_column_list, scroll_form, text_field,
    toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 4] = [
    ("one_hot", "one-hot"),
    ("label", "label"),
    ("target", "target mean"),
    ("collapse", "collapse"),
];

const INCLUDE_NULL_OPTIONS: [(&str, &str); 2] =
    [("false", "ignore nulls"), ("true", "add missing column")];

const KEEP_SOURCE_OPTIONS: [(&str, &str); 2] = [("true", "keep source"), ("false", "drop source")];

/// The id of the form's `prefix` text field.
pub const PREFIX_FIELD: &str = "encode-column-prefix";

/// The id of the form's `categories` text field.
pub const CATEGORIES_FIELD: &str = "encode-column-categories";

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "encode-column-into";

fn default_target(b: &Begin<'_>, column: &str) -> String {
    b.columns
        .iter()
        .find(|c| !c.eq_ignore_ascii_case(column) && is_numeric_column(b, c))
        .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(column)))
        .cloned()
        .unwrap_or_else(|| column.to_string())
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("encode-column")))?;
    let mut draft = Draft::empty("encode-column");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    Ok(draft)
}

/// Switch `method`, clearing every parameter arc forbids in the target mode
/// and seeding required parameters so the preview stays live.
fn set_method(draft: &mut Draft, method: &str, b: &Begin<'_>) {
    let prev_column = draft
        .value("column")
        .filter(|v| !v.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            parse_column_list(draft.value("columns").unwrap_or_default())
                .into_iter()
                .next()
        })
        .or_else(|| b.column.map(str::to_string))
        .or_else(|| b.columns.first().cloned())
        .unwrap_or_default();

    if method == "one_hot" {
        draft.set("method", String::new());
    } else {
        draft.set("method", method.to_string());
    }

    match method {
        "one_hot" => {
            draft.set("columns", String::new());
            draft.set("into", String::new());
            draft.set("target", String::new());
            if !prev_column.is_empty() {
                draft.set("column", prev_column);
            }
        }
        "label" => {
            draft.set("columns", String::new());
            draft.set("into", String::new());
            draft.set("target", String::new());
            draft.set("prefix", String::new());
            draft.set("include_null", String::new());
            draft.set("keep_source", String::new());
            if !prev_column.is_empty() {
                draft.set("column", prev_column);
            }
        }
        "target" => {
            draft.set("columns", String::new());
            draft.set("into", String::new());
            draft.set("categories", String::new());
            draft.set("prefix", String::new());
            draft.set("include_null", String::new());
            draft.set("keep_source", String::new());
            if !prev_column.is_empty() {
                draft.set("column", prev_column.clone());
            }
            if draft.value("target").is_none_or(|v| v.trim().is_empty()) && !prev_column.is_empty()
            {
                draft.set("target", default_target(b, &prev_column));
            }
        }
        "collapse" => {
            draft.set("column", String::new());
            draft.set("target", String::new());
            draft.set("categories", String::new());
            draft.set("prefix", String::new());
            draft.set("include_null", String::new());
            if parse_column_list(draft.value("columns").unwrap_or_default()).is_empty()
                && !prev_column.is_empty()
            {
                draft.set("columns", format_column_list(&[prev_column]));
            }
            if draft.value("into").is_none_or(|v| v.trim().is_empty()) {
                draft.set("into", free_column_name("category", b.columns));
            }
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "encode-column-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("one_hot")
            .to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            set_method(draft, chosen, cx.begin);
            changed = true;
        }

        let method_now = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("one_hot");

        match method_now {
            "one_hot" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "encode-column-source",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "PREFIX");
                let hint = format!("{}_", draft.value("column").unwrap_or("column"));
                if let Some(text) = text_field(ui, draft, "prefix", PREFIX_FIELD, &hint) {
                    draft.set("prefix", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "CATEGORIES (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "categories",
                    CATEGORIES_FIELD,
                    "comma-separated, blank for all",
                ) {
                    draft.set("categories", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NULL VALUES");
                let inc = match draft.value("include_null").map(str::trim) {
                    Some("true") => "true",
                    _ => "false",
                };
                if let Some(choice) = choice_row(ui, &INCLUDE_NULL_OPTIONS, inc) {
                    if choice == "false" {
                        draft.set("include_null", String::new());
                    } else {
                        draft.set("include_null", "true".to_string());
                    }
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "KEEP SOURCE");
                let keep = match draft.value("keep_source").map(str::trim) {
                    Some("false") => "false",
                    _ => "true",
                };
                if let Some(choice) = choice_row(ui, &KEEP_SOURCE_OPTIONS, keep) {
                    if choice == "true" {
                        draft.set("keep_source", String::new());
                    } else {
                        draft.set("keep_source", "false".to_string());
                    }
                    changed = true;
                }
            }
            "label" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "encode-column-source",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN");
                if let Some(text) =
                    text_field(ui, draft, "into", INTO_FIELD, "blank replaces in place")
                {
                    draft.set("into", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "CATEGORIES (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "categories",
                    CATEGORIES_FIELD,
                    "ordered values, e.g. low, medium, high",
                ) {
                    draft.set("categories", text);
                    changed = true;
                }
            }
            "target" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CATEGORY COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "encode-column-source",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "TARGET COLUMN");
                let target_now = draft.value("target").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "encode-column-target",
                    cx.begin.columns,
                    target_now.as_deref(),
                    None,
                ) {
                    draft.set("target", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN");
                if let Some(text) =
                    text_field(ui, draft, "into", INTO_FIELD, "blank replaces in place")
                {
                    draft.set("into", text);
                    changed = true;
                }
            }
            "collapse" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "INDICATOR COLUMNS");
                let selected = parse_column_list(draft.value("columns").unwrap_or_default());
                if let Some(col) = column_checklist(
                    ui,
                    cx,
                    "encode-column-indicators",
                    cx.begin.columns,
                    &selected,
                ) {
                    let before = draft.value("columns").unwrap_or_default().to_string();
                    draft.set("columns", toggle_in_pick_order(&before, &col));
                    changed = true;
                }
                note(ui, cx, "Pick 0/1 indicator columns to collapse.");

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN");
                if let Some(text) =
                    text_field(ui, draft, "into", INTO_FIELD, "required column name")
                {
                    draft.set("into", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "KEEP SOURCES");
                let keep = match draft.value("keep_source").map(str::trim) {
                    Some("false") => "false",
                    _ => "true",
                };
                if let Some(choice) = choice_row(ui, &KEEP_SOURCE_OPTIONS, keep) {
                    if choice == "true" {
                        draft.set("keep_source", String::new());
                    } else {
                        draft.set("keep_source", "false".to_string());
                    }
                    changed = true;
                }
            }
            _ => {}
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "encode-column",
    verb: "encode-column",
    stage: Stage::Shape,
    icon: "hash",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "encoded",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `encode-column`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::test_fact;
    use super::*;
    use crate::operation::OperationDescription;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "encode-column".to_string(),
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
    fn method_switches_clear_forbidden_params_and_seed_required_ones() {
        let cols: Vec<String> = ["city", "house_age", "median_income"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
            test_fact("median_income", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        assert_eq!(draft.value("column"), Some("city"));
        draft.set("prefix", "c_".to_string());
        draft.set("include_null", "true".to_string());

        set_method(&mut draft, "target", &b);
        assert_eq!(draft.value("method"), Some("target"));
        assert_eq!(draft.value("target"), Some("house_age"));
        assert_eq!(draft.value("prefix"), Some(""));
        assert_eq!(draft.value("include_null"), Some(""));

        set_method(&mut draft, "collapse", &b);
        assert_eq!(draft.value("method"), Some("collapse"));
        assert_eq!(draft.value("column"), Some(""));
        assert_eq!(draft.value("columns"), Some("city"));
        assert_eq!(draft.value("into"), Some("category"));

        set_method(&mut draft, "label", &b);
        assert_eq!(draft.value("method"), Some("label"));
        assert_eq!(draft.value("columns"), Some(""));
        assert_eq!(draft.value("column"), Some("city"));
    }
}
