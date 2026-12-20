//! `set-operation` in the window: intersect or subtract rows of the table in
//! front with a second table picked in the spine (`INTERSECT`, `INTERSECT ALL`,
//! `EXCEPT`, `EXCEPT ALL`), shaped in a form in the inspector's Operation
//! section.
//!
//! It starts from `n` on a cell, from "Intersect or subtract tables" on a
//! column header's menu, or from the palette, and each opens the spine's pick
//! first. Once a table is taken, `begin` sets `kind` to `intersect` and, when
//! the two tables do not have the same columns in the same order and share at
//! least one column, seeds `columns` with the shared columns so the preview
//! renders at once. Enter keeps the step (`<table>_set_<other>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, list_contains, note,
    parse_column_list, scroll_form, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

const KINDS: [(&str, &str); 2] = [
    ("intersect", "intersect (in both)"),
    ("except", "except (only in first)"),
];

const DUPLICATES: [(&str, &str); 2] = [("false", "distinct"), ("true", "keep duplicates (ALL)")];

/// Columns in `mine` that also appear in `theirs`, matched without ASCII case
/// as DuckDB folds identifiers.
fn shared_columns(mine: &[String], theirs: &[String]) -> Vec<String> {
    mine.iter()
        .filter(|col| list_contains(theirs, col))
        .cloned()
        .collect()
}

/// Whether `mine` and `theirs` have the same number of columns with identical
/// names in order (case-insensitive).
fn same_column_order(mine: &[String], theirs: &[String]) -> bool {
    mine.len() == theirs.len()
        && mine
            .iter()
            .zip(theirs)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Candidate columns for the form's column picker: the columns shared with the
/// taken table (falling back to the front table's columns when none are shared
/// or when correcting a kept step whose `taken` list is empty).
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
        .ok_or_else(|| format!("{} needs a table in front.", super::title("set-operation")))?;
    let (other, theirs) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("set-operation")
        )
    })?;
    let mut draft = Draft::empty("set-operation");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    draft.set("kind", "intersect".to_string());
    if !same_column_order(b.columns, theirs) {
        let shared = shared_columns(b.columns, theirs);
        if !shared.is_empty() {
            draft.set("columns", format_column_list(&shared));
        }
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "set-operation-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OPERATION");
        let kind = draft
            .value("kind")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("intersect")
            .to_string();
        if let Some(chosen) = choice_row(ui, &KINDS, &kind) {
            draft.set("kind", chosen.to_string());
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DUPLICATES");
        let all = match draft.value("all").map(str::trim) {
            Some("true") => "true",
            _ => "false",
        };
        if let Some(chosen) = choice_row(ui, &DUPLICATES, all) {
            if chosen == "false" {
                draft.set("all", String::new());
            } else {
                draft.set("all", "true".to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS TO COMPARE");
        let candidates = candidate_columns(cx.begin.columns, cx.begin.taken);
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(col) = column_checklist(ui, cx, "set-operation-columns", &candidates, &selected)
        {
            let before = draft.value("columns").unwrap_or_default().to_string();
            draft.set("columns", toggle_in_pick_order(&before, &col));
            changed = true;
        }
        if !selected.is_empty() {
            ui.add_space(spacing::SPACE_2);
            if ui
                .small_button(egui::RichText::new("Compare all columns (*)").font(ui_font()))
                .clicked()
            {
                draft.set("columns", String::new());
                changed = true;
            }
        }
        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Leave all unchecked to compare every column by position.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "set-operation",
    verb: "set-operation",
    stage: Stage::Model,
    icon: "git-branch",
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
        word: "set",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `set-operation`'s slot.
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
            long_name: "set-operation".to_string(),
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
        mine: &[&str],
        taken: &[(String, Vec<String>)],
    ) -> Result<Draft, String> {
        let columns = cols(mine);
        let description = desc();
        let quote = |s: &str| s.to_string();
        begin(&Begin {
            start: Start::Spine { role: "other" },
            table,
            column: None,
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
    fn begin_leaves_columns_unset_when_schemas_match_in_order() {
        let taken = vec![("other_tbl".to_string(), cols(&["ID", "Region", "amount"]))];
        let draft = run_begin(Some("orders"), &["id", "region", "amount"], &taken).expect("begins");
        assert_eq!(draft.on.as_deref(), Some("orders"));
        assert_eq!(
            draft.reads,
            [("other".to_string(), "other_tbl".to_string())]
        );
        assert_eq!(draft.value("kind"), Some("intersect"));
        assert_eq!(draft.value("columns"), None);
        assert_eq!(draft.value("all"), None);
    }

    #[test]
    fn begin_auto_seeds_shared_columns_when_schemas_differ() {
        let taken = vec![("by_age".to_string(), cols(&["HOUSE_AGE", "n"]))];
        let draft =
            run_begin(Some("housing"), &["city", "house_age", "rooms"], &taken).expect("begins");
        assert_eq!(draft.value("kind"), Some("intersect"));
        assert_eq!(draft.value("columns"), Some("house_age"));

        // Same column names in a different order also seed the shared list.
        let reordered = vec![("flipped".to_string(), cols(&["rooms", "city"]))];
        let draft = run_begin(Some("housing"), &["city", "rooms"], &reordered).expect("begins");
        assert_eq!(draft.value("columns"), Some("city, rooms"));

        // No shared columns leaves `columns` unset.
        let disjoint = vec![("other".to_string(), cols(&["x", "y"]))];
        let draft = run_begin(Some("housing"), &["city", "rooms"], &disjoint).expect("begins");
        assert_eq!(draft.value("columns"), None);
    }

    #[test]
    fn begin_errors_when_table_or_taken_is_missing() {
        let title = super::super::title("set-operation");
        let taken = vec![("by_age".to_string(), cols(&["house_age"]))];
        let no_table = run_begin(None, &["house_age"], &taken).unwrap_err();
        assert!(no_table.starts_with(&title), "{no_table}");

        let no_taken = run_begin(Some("housing"), &["house_age"], &[]).unwrap_err();
        assert!(no_taken.starts_with(&title), "{no_taken}");
    }

    #[test]
    fn candidate_columns_uses_shared_when_taken_else_front_columns() {
        let mine = cols(&["city", "house_age", "rooms"]);
        let taken = vec![("by_age".to_string(), cols(&["HOUSE_AGE", "n"]))];
        assert_eq!(candidate_columns(&mine, &taken), cols(&["house_age"]));

        let disjoint = vec![("other".to_string(), cols(&["x"]))];
        assert_eq!(candidate_columns(&mine, &disjoint), mine);
        assert_eq!(candidate_columns(&mine, &[]), mine);
    }
}
