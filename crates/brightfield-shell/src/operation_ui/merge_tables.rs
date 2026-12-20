//! `merge-tables` in the window: merge incoming rows from a second table into
//! the table in front by `upsert`, `update_only`, `insert_new`, `sync_flag`,
//! `replace_slice`, or `history` (SCD Type 2), shaped in a form in the
//! inspector's Operation section.
//!
//! It starts from `shift-j` on a cell, from "Merge into a table" on a column
//! header's menu, or from the palette, and each opens the spine's pick first.
//! Once a table is taken, `begin` proposes key columns and opens in `upsert`
//! mode; switching modes clears mode-forbidden parameters and seeds required
//! ones so previews stay live. Enter keeps the step
//! (`<table>_merged_with_<other>`).

use brightfield_ossie::Model;
use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, format_column_list, list_contains,
    parse_column_list, remove_from_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's field for `effective_at` in `history` mode.
pub const EFFECTIVE_AT_FIELD: &str = "merge-tables-effective-at";

/// The id of the form's field for `valid_from_column` in `history` mode.
pub const VALID_FROM_FIELD: &str = "merge-tables-valid-from";

/// The id of the form's field for `valid_to_column` in `history` mode.
pub const VALID_TO_FIELD: &str = "merge-tables-valid-to";

/// The id of the form's field for `insert_flag` in `sync_flag` mode.
pub const INSERT_FLAG_FIELD: &str = "merge-tables-insert-flag";

/// The id of the form's field for `update_flag` in `sync_flag` mode.
pub const UPDATE_FLAG_FIELD: &str = "merge-tables-update-flag";

/// The id of the form's field for `delete_flag` in `sync_flag` mode.
pub const DELETE_FLAG_FIELD: &str = "merge-tables-delete-flag";

/// Fallback text field for `flag_column` when correcting.
pub const FLAG_COLUMN_FIELD: &str = "merge-tables-flag-column";

const MODES: [(&str, &str); 6] = [
    ("upsert", "upsert"),
    ("update_only", "update only"),
    ("insert_new", "insert new"),
    ("sync_flag", "sync flag"),
    ("replace_slice", "replace slice"),
    ("history", "history (SCD2)"),
];

const SLICE_MODES: [(&str, &str); 2] = [
    ("slice_by", "partition columns"),
    ("range_column", "ordered range"),
];

fn shared_columns(mine: &[String], theirs: &[String]) -> Vec<String> {
    mine.iter()
        .filter(|col| list_contains(theirs, col))
        .cloned()
        .collect()
}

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

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("upsert")
}

fn non_empty(draft: &Draft, key: &str) -> bool {
    draft.value(key).is_some_and(|v| !v.trim().is_empty())
}

fn slice_mode_of(draft: &Draft) -> &'static str {
    if let Some(m) = draft.form_mode {
        if m == "range_column" {
            return "range_column";
        }
        if m == "slice_by" {
            return "slice_by";
        }
    }
    if non_empty(draft, "range_column") && !non_empty(draft, "slice_by") {
        "range_column"
    } else {
        "slice_by"
    }
}

/// Switch `draft` to `mode`, clearing mode-forbidden arguments and seeding
/// required parameters so previews stay live.
fn switch_mode(draft: &mut Draft, mode: &str, shared: &[String], theirs: &[String]) {
    if mode == "upsert" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    if mode != "sync_flag" {
        draft.set("flag_column", String::new());
        draft.set("insert_flag", String::new());
        draft.set("update_flag", String::new());
        draft.set("delete_flag", String::new());
    }
    if mode != "replace_slice" {
        draft.set("slice_by", String::new());
        draft.set("range_column", String::new());
        draft.form_mode = None;
        if !non_empty(draft, "keys") {
            if let Some(first) = shared.first() {
                draft.set("keys", format_column_list(std::slice::from_ref(first)));
            }
        }
    }
    if mode != "history" {
        draft.set("effective_at", String::new());
        draft.set("valid_from_column", String::new());
        draft.set("valid_to_column", String::new());
    }
    match mode {
        "insert_new" => {
            draft.set("columns", String::new());
        }
        "replace_slice" => {
            draft.set("keys", String::new());
            draft.set("columns", String::new());
            draft.form_mode = Some("slice_by");
            if !non_empty(draft, "slice_by") && !non_empty(draft, "range_column") {
                if let Some(first) = shared.first() {
                    draft.set("slice_by", format_column_list(std::slice::from_ref(first)));
                }
            }
        }
        "sync_flag" if !non_empty(draft, "flag_column") => {
            let keys = parse_column_list(draft.value("keys").unwrap_or_default());
            let preferred = theirs
                .iter()
                .find(|c| {
                    matches!(
                        c.to_ascii_lowercase().as_str(),
                        "flag" | "op" | "action" | "sync_flag"
                    )
                })
                .or_else(|| theirs.iter().rev().find(|c| !list_contains(&keys, c)))
                .or_else(|| theirs.first());
            if let Some(col) = preferred {
                draft.set("flag_column", col.clone());
            }
        }
        "history" => {
            let keys = parse_column_list(draft.value("keys").unwrap_or_default());
            if !non_empty(draft, "columns") {
                let tracked: Vec<String> = shared
                    .iter()
                    .filter(|c| {
                        !list_contains(&keys, c)
                            && !c.eq_ignore_ascii_case("valid_from")
                            && !c.eq_ignore_ascii_case("valid_to")
                    })
                    .cloned()
                    .collect();
                if !tracked.is_empty() {
                    draft.set("columns", format_column_list(&tracked));
                }
            }
            if !non_empty(draft, "effective_at") {
                draft.set("effective_at", "DATE '2026-01-01'".to_string());
            }
        }
        _ => {}
    }
}

fn switch_slice_mode(draft: &mut Draft, next: &'static str, shared: &[String]) {
    draft.form_mode = Some(next);
    if next == "slice_by" {
        draft.set("range_column", String::new());
        if !non_empty(draft, "slice_by") {
            if let Some(first) = shared.first() {
                draft.set("slice_by", format_column_list(std::slice::from_ref(first)));
            }
        }
    } else {
        draft.set("slice_by", String::new());
        if !non_empty(draft, "range_column") {
            if let Some(first) = shared.first() {
                draft.set("range_column", first.clone());
            }
        }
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
        .ok_or_else(|| format!("{} needs a table in front.", super::title("merge-tables")))?;
    let (other, theirs) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("merge-tables")
        )
    })?;
    let mut draft = Draft::empty("merge-tables");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    let shared = shared_columns(b.columns, theirs);
    let keys = proposed_keys(b, table, other, &shared);
    if !keys.is_empty() {
        draft.set("keys", format_column_list(&keys));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let candidates = candidate_columns(cx.begin.columns, cx.begin.taken);
    let theirs: Vec<String> = cx
        .begin
        .taken
        .first()
        .map(|(_, cols)| cols.clone())
        .unwrap_or_default();

    scroll_form(ui, "merge-tables-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MERGE MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            switch_mode(draft, chosen, &candidates, &theirs);
            changed = true;
        }
        let mode = mode_of(draft).to_string();

        if mode != "replace_slice" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "KEY COLUMNS");
            let keys = parse_column_list(draft.value("keys").unwrap_or_default());
            if let Some(col) = column_checklist(ui, cx, "merge-tables-keys", &candidates, &keys) {
                let before = draft.value("keys").unwrap_or_default().to_string();
                let updated = toggle_in_pick_order(&before, &col);
                let next_keys = parse_column_list(&updated);
                draft.set("keys", updated);
                if list_contains(&next_keys, &col) {
                    let cols_before = draft.value("columns").unwrap_or_default().to_string();
                    let pruned = remove_from_list(&cols_before, &col);
                    if pruned != cols_before {
                        draft.set("columns", pruned);
                    }
                }
                changed = true;
            }
        }

        if matches!(
            mode.as_str(),
            "upsert" | "update_only" | "sync_flag" | "history"
        ) {
            ui.add_space(spacing::SPACE_4);
            let label = if mode == "history" {
                "TRACKED COLUMNS (REQUIRED)"
            } else {
                "COLUMNS TO UPDATE (OPTIONAL)"
            };
            caption(ui, cx, label);
            let keys = parse_column_list(draft.value("keys").unwrap_or_default());
            let non_key: Vec<String> = candidates
                .iter()
                .filter(|c| !list_contains(&keys, c))
                .cloned()
                .collect();
            let selected = parse_column_list(draft.value("columns").unwrap_or_default());
            if let Some(col) = column_checklist(ui, cx, "merge-tables-columns", &non_key, &selected)
            {
                let before = draft.value("columns").unwrap_or_default().to_string();
                draft.set("columns", toggle_in_pick_order(&before, &col));
                changed = true;
            }
        }

        if mode == "sync_flag" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "FLAG COLUMN");
            if theirs.is_empty() {
                if let Some(text) = text_field(ui, draft, "flag_column", FLAG_COLUMN_FIELD, "flag")
                {
                    draft.set("flag_column", text);
                    changed = true;
                }
            } else if let Some(Some(picked)) = column_single_select(
                ui,
                cx,
                "merge-tables-flag-column-select",
                &theirs,
                draft.value("flag_column"),
                None,
            ) {
                draft.set("flag_column", picked);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "INSERT / UPDATE / DELETE FLAGS");
            if let Some(text) = text_field(ui, draft, "insert_flag", INSERT_FLAG_FIELD, "I") {
                draft.set("insert_flag", text);
                changed = true;
            }
            if let Some(text) = text_field(ui, draft, "update_flag", UPDATE_FLAG_FIELD, "U") {
                draft.set("update_flag", text);
                changed = true;
            }
            if let Some(text) = text_field(ui, draft, "delete_flag", DELETE_FLAG_FIELD, "D") {
                draft.set("delete_flag", text);
                changed = true;
            }
        }

        if mode == "replace_slice" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "REPLACE BY");
            let slice_mode = slice_mode_of(draft);
            if let Some(chosen) = choice_row(ui, &SLICE_MODES, slice_mode) {
                switch_slice_mode(draft, chosen, &candidates);
                changed = true;
            }
            let slice_mode = slice_mode_of(draft);
            ui.add_space(spacing::SPACE_4);
            if slice_mode == "slice_by" {
                caption(ui, cx, "PARTITION COLUMNS");
                let selected = parse_column_list(draft.value("slice_by").unwrap_or_default());
                if let Some(col) =
                    column_checklist(ui, cx, "merge-tables-slice-by", &candidates, &selected)
                {
                    let before = draft.value("slice_by").unwrap_or_default().to_string();
                    draft.set("slice_by", toggle_in_pick_order(&before, &col));
                    changed = true;
                }
            } else {
                caption(ui, cx, "ORDERED RANGE COLUMN");
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "merge-tables-range-column",
                    &candidates,
                    draft.value("range_column"),
                    None,
                ) {
                    draft.set("range_column", picked);
                    changed = true;
                }
            }
        }

        if mode == "history" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "EFFECTIVE AT (SQL EXPRESSION)");
            if let Some(text) = text_field(
                ui,
                draft,
                "effective_at",
                EFFECTIVE_AT_FIELD,
                "DATE '2026-01-01'",
            ) {
                draft.set("effective_at", text);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "VALID FROM COLUMN");
            if let Some(text) = text_field(
                ui,
                draft,
                "valid_from_column",
                VALID_FROM_FIELD,
                "valid_from",
            ) {
                draft.set("valid_from_column", text);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "VALID TO COLUMN");
            if let Some(text) = text_field(ui, draft, "valid_to_column", VALID_TO_FIELD, "valid_to")
            {
                draft.set("valid_to_column", text);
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
    long_name: "merge-tables",
    verb: "merge-tables",
    stage: Stage::Model,
    icon: "database",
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
        word: "merged_with",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `merge-tables`' slot.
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
            long_name: "merge-tables".to_string(),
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

    #[test]
    fn begin_proposes_shared_key_in_upsert_mode() {
        let mine = cols(&["id", "val"]);
        let taken = vec![("incoming".to_string(), cols(&["id", "val"]))];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Spine { role: "other" },
            table: Some("target"),
            column: Some("id"),
            columns: &mine,
            facts: &[],
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("keys"), Some("id"));
        assert_eq!(draft.value("mode"), None);
    }

    #[test]
    fn switch_mode_clears_forbidden_parameters_across_all_six_modes() {
        let shared = cols(&["id", "val", "valid_from", "valid_to"]);
        let theirs = cols(&["id", "val", "flag"]);
        let mut draft = Draft::empty("merge-tables");
        draft.set("keys", "id".to_string());
        draft.set("columns", "val".to_string());

        switch_mode(&mut draft, "insert_new", &shared, &theirs);
        assert_eq!(draft.value("columns"), Some(""));

        switch_mode(&mut draft, "sync_flag", &shared, &theirs);
        assert_eq!(draft.value("flag_column"), Some("flag"));

        switch_mode(&mut draft, "replace_slice", &shared, &theirs);
        assert_eq!(draft.value("keys"), Some(""));
        assert_eq!(draft.value("flag_column"), Some(""));
        assert_eq!(draft.value("slice_by"), Some("id"));

        switch_slice_mode(&mut draft, "range_column", &shared);
        assert_eq!(draft.value("slice_by"), Some(""));
        assert_eq!(draft.value("range_column"), Some("id"));

        switch_mode(&mut draft, "history", &shared, &theirs);
        assert_eq!(draft.value("range_column"), Some(""));
        assert_eq!(draft.value("keys"), Some("id"));
        assert_eq!(draft.value("columns"), Some("val"));
        assert_eq!(draft.value("effective_at"), Some("DATE '2026-01-01'"));

        switch_mode(&mut draft, "upsert", &shared, &theirs);
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("effective_at"), Some(""));
    }
}
