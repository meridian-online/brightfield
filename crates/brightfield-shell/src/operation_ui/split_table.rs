//! `split-table` in the window: divide a table into branches or chunks by a
//! key, fixed chunk size, equal or hash-partitioned parts, or a SQL condition,
//! asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-s` on a cell, from "Split a table" on a column
//! header's menu, or from the palette. It opens in `by_key` mode on the
//! cursor's column, tagging rows with their split number, so the preview
//! renders at once and Enter keeps the step (`<table>_split_by_<column>`, or
//! `<table>_split` when the active mode names no column).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, free_column_name, list_contains, scroll_form,
    stepped_int_field, text_field, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `value` field (`by_key`).
pub const VALUE_FIELD: &str = "split-table-value";

/// The id of the form's `size` field (`by_size`).
pub const SIZE_FIELD: &str = "split-table-size";

/// The id of the form's `parts` field (`by_parts`).
pub const PARTS_FIELD: &str = "split-table-parts";

/// The id of the form's `part` field (`by_key`, `by_size`, `by_parts`).
pub const PART_FIELD: &str = "split-table-part";

/// The id of the form's `condition` field (`by_condition`).
pub const CONDITION_FIELD: &str = "split-table-condition";

/// The id of the form's `order_by` field (`by_size`, `by_parts`).
pub const ORDER_BY_FIELD: &str = "split-table-order-by";

/// The id of the form's `split_column` field.
pub const SPLIT_COLUMN_FIELD: &str = "split-table-split-column";

const MODES: [(&str, &str); 4] = [
    ("by_key", "by key"),
    ("by_size", "by size"),
    ("by_parts", "by parts"),
    ("by_condition", "by condition"),
];

const BRANCHES: [(&str, &str); 3] = [
    ("all", "all rows"),
    ("matching", "matching"),
    ("remainder", "remainder"),
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("split-table")))?;
    let mut draft = Draft::empty("split-table");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    if list_contains(b.columns, "split") {
        draft.set("split_column", free_column_name("split", b.columns));
    }
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("by_key")
}

fn non_empty(draft: &Draft, key: &str) -> bool {
    draft.value(key).is_some_and(|v| !v.trim().is_empty())
}

fn extracts_branch(draft: &Draft) -> bool {
    non_empty(draft, "value")
        || non_empty(draft, "part")
        || matches!(
            draft.value("branch").map(str::trim),
            Some("matching" | "remainder")
        )
}

/// Restore a clash-free `split_column` when leaving branch extraction back to
/// tagging rows on a table that already has a `split` column
/// (`leaving_branch_extraction_restores_clash_free_split_column`).
fn restore_clash_free_split_column(draft: &mut Draft, was_extracting: bool, columns: &[String]) {
    if was_extracting
        && !extracts_branch(draft)
        && !non_empty(draft, "split_column")
        && list_contains(columns, "split")
    {
        draft.set("split_column", free_column_name("split", columns));
    }
}

/// Switch `mode`, clearing arguments forbidden in the new mode and seeding
/// required ones with sensible defaults so the preview stays live.
fn set_mode(draft: &mut Draft, mode: &str, b: &Begin<'_>) {
    let was_extracting = extracts_branch(draft);
    draft.set("mode", mode.to_string());
    let fallback_col = b
        .column
        .or_else(|| b.columns.first().map(String::as_str))
        .unwrap_or_default();
    match mode {
        "by_key" => {
            for key in ["size", "parts", "condition", "branch", "order_by"] {
                draft.set(key, String::new());
            }
            if !non_empty(draft, "column") && !fallback_col.is_empty() {
                draft.set("column", fallback_col.to_string());
            }
        }
        "by_size" => {
            for key in ["column", "value", "parts", "condition", "branch"] {
                draft.set(key, String::new());
            }
            if !non_empty(draft, "size") {
                draft.set("size", "10".to_string());
            }
        }
        "by_parts" => {
            for key in ["value", "size", "condition", "branch"] {
                draft.set(key, String::new());
            }
            if !non_empty(draft, "parts") {
                draft.set("parts", "4".to_string());
            }
            if non_empty(draft, "column") && non_empty(draft, "order_by") {
                draft.set("order_by", String::new());
            }
            if let (Some(part), Some(parts)) = (
                draft
                    .value("part")
                    .and_then(|v| v.trim().parse::<i64>().ok()),
                draft
                    .value("parts")
                    .and_then(|v| v.trim().parse::<i64>().ok()),
            ) {
                if part > parts {
                    draft.set("part", String::new());
                }
            }
        }
        "by_condition" => {
            for key in ["column", "value", "size", "parts", "part", "order_by"] {
                draft.set(key, String::new());
            }
            if !non_empty(draft, "condition") && !fallback_col.is_empty() {
                draft.set(
                    "condition",
                    format!("{} IS NOT NULL", (b.quote)(fallback_col)),
                );
            }
        }
        _ => {}
    }
    restore_clash_free_split_column(draft, was_extracting, b.columns);
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let was_extracting = extracts_branch(draft);
    let mut changed = false;
    scroll_form(ui, "split-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen, cx.begin);
            changed = true;
        }

        let mode_now = mode_of(draft).to_string();
        match mode_now.as_str() {
            "by_key" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "KEY COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "split-table-key-column",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "EXTRACT VALUE");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "value",
                    VALUE_FIELD,
                    "optional SQL literal, e.g. 'north'",
                ) {
                    if !text.trim().is_empty() {
                        draft.set("part", String::new());
                        draft.set("split_column", String::new());
                    }
                    draft.set("value", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "OR EXTRACT PART");
                if let Some(text) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "part",
                        id: PART_FIELD,
                        prefix: "Part",
                        suffix: "",
                        hint: "all",
                        bounds: (1, i64::MAX),
                    },
                ) {
                    if !text.trim().is_empty() {
                        draft.set("value", String::new());
                        draft.set("split_column", String::new());
                    }
                    draft.set("part", text);
                    changed = true;
                }
            }
            "by_size" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "ROWS PER CHUNK");
                if let Some(text) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "size",
                        id: SIZE_FIELD,
                        prefix: "Every",
                        suffix: "rows",
                        hint: "10",
                        bounds: (1, i64::MAX),
                    },
                ) {
                    draft.set("size", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "ORDER BY");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "order_by",
                    ORDER_BY_FIELD,
                    "optional, e.g. id asc",
                ) {
                    draft.set("order_by", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "EXTRACT CHUNK");
                if let Some(text) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "part",
                        id: PART_FIELD,
                        prefix: "Chunk",
                        suffix: "",
                        hint: "all",
                        bounds: (1, i64::MAX),
                    },
                ) {
                    if !text.trim().is_empty() {
                        draft.set("split_column", String::new());
                    }
                    draft.set("part", text);
                    changed = true;
                }
            }
            "by_parts" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NUMBER OF PARTS");
                if let Some(text) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "parts",
                        id: PARTS_FIELD,
                        prefix: "Into",
                        suffix: "parts",
                        hint: "4",
                        bounds: (2, i64::MAX),
                    },
                ) {
                    draft.set("parts", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "HASH BY COLUMN");
                let hash_col = draft
                    .value("column")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string);
                if let Some(picked) = column_single_select(
                    ui,
                    cx,
                    "split-table-hash-column",
                    cx.begin.columns,
                    hash_col.as_deref(),
                    Some("(equal row tiles)"),
                ) {
                    match picked {
                        Some(col) => {
                            draft.set("column", col);
                            draft.set("order_by", String::new());
                        }
                        None => draft.set("column", String::new()),
                    }
                    changed = true;
                }

                if !non_empty(draft, "column") {
                    ui.add_space(spacing::SPACE_2);
                    caption(ui, cx, "ORDER BY");
                    if let Some(text) = text_field(
                        ui,
                        draft,
                        "order_by",
                        ORDER_BY_FIELD,
                        "optional, e.g. id asc",
                    ) {
                        draft.set("order_by", text);
                        changed = true;
                    }
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "EXTRACT PART");
                let max_part = draft
                    .value("parts")
                    .and_then(|v| v.trim().parse::<i64>().ok())
                    .filter(|&n| n >= 2)
                    .unwrap_or(i64::MAX);
                if let Some(text) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "part",
                        id: PART_FIELD,
                        prefix: "Part",
                        suffix: "",
                        hint: "all",
                        bounds: (1, max_part),
                    },
                ) {
                    if !text.trim().is_empty() {
                        draft.set("split_column", String::new());
                    }
                    draft.set("part", text);
                    changed = true;
                }
            }
            "by_condition" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CONDITION");
                if let Some(text) =
                    text_field(ui, draft, "condition", CONDITION_FIELD, "e.g. amount > 100")
                {
                    draft.set("condition", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "KEEP");
                let branch = draft
                    .value("branch")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("all")
                    .to_string();
                if let Some(chosen) = choice_row(ui, &BRANCHES, &branch) {
                    draft.set("branch", chosen.to_string());
                    if chosen != "all" {
                        draft.set("split_column", String::new());
                    }
                    changed = true;
                }
            }
            _ => {}
        }

        if !extracts_branch(draft) {
            restore_clash_free_split_column(draft, was_extracting, cx.begin.columns);
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TAG COLUMN");
            if let Some(text) = text_field(ui, draft, "split_column", SPLIT_COLUMN_FIELD, "split") {
                draft.set("split_column", text);
                changed = true;
            }
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "split-table",
    verb: "split-table",
    stage: Stage::Shape,
    icon: "git-branch",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "split",
        from: By::Name("column"),
        with_by: true,
    },
};

/// `split-table`'s slot.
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
            long_name: "split-table".to_string(),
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
    fn switching_modes_clears_forbidden_args_and_seeds_defaults() {
        let cols: Vec<String> = ["city", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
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
        assert_eq!(draft.value("column"), Some("city"));

        set_mode(&mut draft, "by_size", &b);
        assert_eq!(draft.value("size"), Some("10"));
        assert_eq!(draft.value("column"), Some(""));

        set_mode(&mut draft, "by_parts", &b);
        assert_eq!(draft.value("parts"), Some("4"));
        assert_eq!(draft.value("size"), Some(""));

        set_mode(&mut draft, "by_condition", &b);
        assert_eq!(draft.value("condition"), Some("city IS NOT NULL"));
        assert_eq!(draft.value("parts"), Some(""));

        set_mode(&mut draft, "by_key", &b);
        assert_eq!(draft.value("column"), Some("city"));
        assert_eq!(draft.value("condition"), Some(""));
    }

    #[test]
    fn leaving_branch_extraction_restores_clash_free_split_column() {
        let cols: Vec<String> = ["city", "split"].iter().map(|c| (*c).to_string()).collect();
        let d = desc();
        let q = |s: &str| s.to_string();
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
        assert_eq!(draft.value("split_column"), Some("split_2"));

        // Extracting a value clears `split_column`.
        draft.set("value", "'Alameda'".to_string());
        draft.set("split_column", String::new());
        assert!(extracts_branch(&draft));

        // Clearing `value` transitions back to tagging and restores `split_2`.
        let was_extracting = extracts_branch(&draft);
        draft.set("value", String::new());
        restore_clash_free_split_column(&mut draft, was_extracting, &cols);
        assert_eq!(draft.value("split_column"), Some("split_2"));

        // Switching from a branch-extracting `by_condition` back to `by_key` restores it too.
        set_mode(&mut draft, "by_condition", &b);
        draft.set("branch", "matching".to_string());
        draft.set("split_column", String::new());
        set_mode(&mut draft, "by_key", &b);
        assert_eq!(draft.value("split_column"), Some("split_2"));
    }
}
