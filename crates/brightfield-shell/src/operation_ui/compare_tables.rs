//! `compare-tables` in the window: compare two tables to flag added, removed,
//! and changed rows, list differing cells, or summarise differences, shaped in
//! a form in the inspector's Operation section.
//!
//! It starts from `d` on a cell, from "Compare two tables" on a column
//! header's menu, or from the palette, and each opens the spine's pick first.
//! Once a table is taken, `begin` proposes key columns from the Protocol model,
//! the cursor column, or the first shared column and opens in `rows` mode (or
//! keyless `summary` mode when the two tables share no column). Enter keeps
//! the step (`<table>_compared_to_<other>`).

use brightfield_ossie::Model;
use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, list_contains, note,
    parse_column_list, remove_from_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's field for the status column name in `rows` mode.
pub const STATUS_COLUMN_FIELD: &str = "compare-tables-status-column";

const MODES: [(&str, &str); 3] = [("rows", "rows"), ("cells", "cells"), ("summary", "summary")];

const INCLUDE_SAME: [(&str, &str); 2] =
    [("false", "differences only"), ("true", "include unchanged")];

/// Columns in `mine` that also appear in `theirs` (case-insensitive).
fn shared_columns(mine: &[String], theirs: &[String]) -> Vec<String> {
    mine.iter()
        .filter(|col| list_contains(theirs, col))
        .cloned()
        .collect()
}

/// Same-name key columns from the first relationship in `model` joining `table`
/// and `other` in either direction.
fn model_shared_keys(model: &Model, table: &str, other: &str) -> Option<Vec<String>> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let pairs: Vec<(&String, &String)> = model.relationships.iter().find_map(|r| {
        if same(&r.from, table) && same(&r.to, other) {
            Some(r.from_columns.iter().zip(&r.to_columns).collect())
        } else if same(&r.from, other) && same(&r.to, table) {
            Some(r.to_columns.iter().zip(&r.from_columns).collect())
        } else {
            None
        }
    })?;
    if !pairs.is_empty() && pairs.iter().all(|(mine, theirs)| same(mine, theirs)) {
        Some(pairs.iter().map(|(mine, _)| (*mine).clone()).collect())
    } else {
        None
    }
}

/// Propose key column(s) shared by `b`'s table and `other`.
fn proposed_keys(b: &Begin<'_>, table: &str, other: &str, shared: &[String]) -> Vec<String> {
    if let Some(keys) = b
        .model
        .and_then(|model| model_shared_keys(model, table, other))
    {
        return keys;
    }
    if let Some(col) = b.column {
        if let Some(found) = shared.iter().find(|c| c.eq_ignore_ascii_case(col)) {
            return vec![found.clone()];
        }
    }
    shared.first().cloned().into_iter().collect()
}

/// Current comparison mode (`rows` by default).
fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("rows")
}

/// Switch `draft` to `mode`, clearing mode-forbidden arguments and seeding
/// required ones so previews stay live.
fn switch_mode(draft: &mut Draft, mode: &str, candidates: &[String]) {
    if mode == "rows" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    if mode != "rows" {
        draft.set("include_same", String::new());
        draft.set("status_column", String::new());
    }
    let mut keys = parse_column_list(draft.value("keys").unwrap_or_default());
    if matches!(mode, "rows" | "cells") && keys.is_empty() {
        if let Some(first) = candidates.first() {
            keys.push(first.clone());
            draft.set("keys", format_column_list(&keys));
        }
    }
    if mode == "cells" {
        let cols = parse_column_list(draft.value("columns").unwrap_or_default());
        let non_key: Vec<String> = candidates
            .iter()
            .filter(|c| !list_contains(&keys, c))
            .cloned()
            .collect();
        if cols.is_empty() && !non_key.is_empty() {
            draft.set("columns", format_column_list(&non_key));
        }
    } else if mode == "summary" && keys.is_empty() {
        draft.set("columns", String::new());
    }
}

fn candidate_columns(mine: &[String], taken: &[(String, Vec<String>)]) -> Vec<String> {
    if let Some((_, theirs)) = taken.first() {
        let shared = shared_columns(mine, theirs);
        if !shared.is_empty() {
            return shared;
        }
    }
    mine.to_vec()
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("compare-tables")))?;
    let (other, theirs) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("compare-tables")
        )
    })?;
    let mut draft = Draft::empty("compare-tables");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    let shared = shared_columns(b.columns, theirs);
    let keys = proposed_keys(b, table, other, &shared);
    if keys.is_empty() {
        draft.set("mode", "summary".to_string());
    } else {
        draft.set("keys", format_column_list(&keys));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let candidates = candidate_columns(cx.begin.columns, cx.begin.taken);

    scroll_form(ui, "compare-tables-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            switch_mode(draft, chosen, &candidates);
            changed = true;
        }
        let mode = mode_of(draft).to_string();

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "KEY COLUMNS");
        let keys = parse_column_list(draft.value("keys").unwrap_or_default());
        if let Some(col) = column_checklist(ui, cx, "compare-tables-keys", &candidates, &keys) {
            let before = draft.value("keys").unwrap_or_default().to_string();
            let updated = toggle_in_pick_order(&before, &col);
            let next_keys = parse_column_list(&updated);
            draft.set("keys", updated);
            // Keep `keys` and `columns` disjoint.
            if list_contains(&next_keys, &col) {
                let cols_before = draft.value("columns").unwrap_or_default().to_string();
                let pruned = remove_from_list(&cols_before, &col);
                if pruned != cols_before {
                    draft.set("columns", pruned);
                }
            }
            if mode == "summary" && next_keys.is_empty() {
                draft.set("columns", String::new());
            }
            changed = true;
        }
        let keys = parse_column_list(draft.value("keys").unwrap_or_default());
        if mode == "summary" {
            note(
                ui,
                cx,
                "Leave keys empty to compare whole rows as multisets.",
            );
        }

        if mode != "summary" || !keys.is_empty() {
            ui.add_space(spacing::SPACE_4);
            let col_caption = if mode == "cells" {
                "COLUMNS TO COMPARE (REQUIRED)"
            } else {
                "COLUMNS TO COMPARE (OPTIONAL)"
            };
            caption(ui, cx, col_caption);
            let non_key: Vec<String> = candidates
                .iter()
                .filter(|c| !list_contains(&keys, c))
                .cloned()
                .collect();
            let selected_cols = parse_column_list(draft.value("columns").unwrap_or_default());
            if let Some(col) =
                column_checklist(ui, cx, "compare-tables-columns", &non_key, &selected_cols)
            {
                let before = draft.value("columns").unwrap_or_default().to_string();
                draft.set("columns", toggle_in_pick_order(&before, &col));
                changed = true;
            }
        }

        if mode == "rows" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "UNCHANGED ROWS");
            let inc = match draft.value("include_same").map(str::trim) {
                Some("true") => "true",
                _ => "false",
            };
            if let Some(chosen) = choice_row(ui, &INCLUDE_SAME, inc) {
                if chosen == "false" {
                    draft.set("include_same", String::new());
                } else {
                    draft.set("include_same", "true".to_string());
                }
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "STATUS COLUMN");
            if let Some(text) =
                text_field(ui, draft, "status_column", STATUS_COLUMN_FIELD, "status")
            {
                draft.set("status_column", text);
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
    long_name: "compare-tables",
    verb: "compare-tables",
    stage: Stage::Model,
    icon: "arrows-sort",
    starts: &[
        Start::Spine { role: "other" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "compared_to",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `compare-tables`' slot.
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
            long_name: "compare-tables".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn cols(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_string()).collect()
    }

    fn run_begin(
        table: Option<&str>,
        column: Option<&str>,
        mine: &[&str],
        taken: &[(String, Vec<String>)],
    ) -> Result<Draft, String> {
        let columns = cols(mine);
        let description = desc();
        let quote = |s: &str| s.to_string();
        begin(&Begin {
            start: Start::Spine { role: "other" },
            table,
            column,
            columns: &columns,
            facts: &[],
            description: &description,
            taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &quote,
        })
    }

    #[test]
    fn begin_proposes_shared_key_or_falls_back_to_summary() {
        let taken = vec![("v2".to_string(), cols(&["id", "val"]))];
        let draft = run_begin(Some("v1"), Some("id"), &["id", "val"], &taken).expect("begins");
        assert_eq!(draft.value("keys"), Some("id"));
        assert_eq!(draft.value("mode"), None);

        let disjoint = vec![("other".to_string(), cols(&["x", "y"]))];
        let draft = run_begin(Some("v1"), Some("id"), &["id", "val"], &disjoint).expect("begins");
        assert_eq!(draft.value("mode"), Some("summary"));
        assert_eq!(draft.value("keys"), None);
    }

    #[test]
    fn switch_mode_clears_forbidden_args_and_seeds_cells_columns() {
        let candidates = cols(&["id", "val", "note"]);
        let mut draft = Draft::empty("compare-tables");
        draft.set("keys", "id".to_string());
        draft.set("include_same", "true".to_string());
        draft.set("status_column", "diff_status".to_string());

        switch_mode(&mut draft, "cells", &candidates);
        assert_eq!(draft.value("mode"), Some("cells"));
        assert_eq!(draft.value("include_same"), Some(""));
        assert_eq!(draft.value("status_column"), Some(""));
        assert_eq!(draft.value("columns"), Some("val, note"));

        // Switching to keyless summary clears `columns`.
        draft.set("keys", String::new());
        switch_mode(&mut draft, "summary", &candidates);
        assert_eq!(draft.value("mode"), Some("summary"));
        assert_eq!(draft.value("columns"), Some(""));
    }

    #[test]
    fn begin_refuses_when_table_or_taken_is_missing() {
        let title = super::super::title("compare-tables");
        let taken = vec![("v2".to_string(), cols(&["id"]))];
        assert!(run_begin(None, None, &["id"], &taken)
            .unwrap_err()
            .starts_with(&title));
        assert!(run_begin(Some("v1"), None, &["id"], &[])
            .unwrap_err()
            .starts_with(&title));
    }
}
