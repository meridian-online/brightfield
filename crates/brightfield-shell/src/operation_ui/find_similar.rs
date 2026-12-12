//! `find-similar` in the window: measure vector distance or similarity across
//! rows in the current table or against an optional candidate table, returning
//! top-`k` nearest matches or pairwise scores, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from `[` on a cell, from "Find similar rows" on a column header's
//! menu, from the Model ribbon tab, or from the palette. It opens in `nearest`
//! mode with Euclidean distance over the table itself (self-comparison),
//! choosing an identifier column and up to four numeric feature columns so the
//! preview runs live at once. When the Protocol holds other tables, an inline
//! picker lets the analyst compare against another table (`other`) and specify
//! `other_id_column` / `other_columns`. Enter keeps the step
//! (`<table>_similar`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_checklist, column_single_select, format_column_list,
    is_numeric_column, note, parse_column_list, scroll_form, stepped_int_field, text_field,
    toggle_in_pick_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 2] = [("nearest", "top-k nearest"), ("pairwise", "pairwise")];

const METRICS: [(&str, &str); 4] = [
    ("euclidean", "euclidean"),
    ("cosine_distance", "cosine dist"),
    ("cosine_similarity", "cosine sim"),
    ("inner_product", "inner product"),
];

/// Maximum numeric feature columns preselected on open.
const INITIAL_FEATURE_CAP: usize = 4;

/// The id of the form's `k` stepped integer field.
pub const K_FIELD: &str = "find-similar-k";

/// The id of the form's `threshold` text field.
pub const THRESHOLD_FIELD: &str = "find-similar-threshold";

/// The id of the form's `score_column` text field.
pub const SCORE_COLUMN_FIELD: &str = "find-similar-score-column";

/// The id of the form's `other_id_column` text field (used when candidate
/// columns are not known yet).
pub const OTHER_ID_FIELD: &str = "find-similar-other-id";

/// The id of the form's `other_columns` text field (used when candidate
/// columns are not known yet).
pub const OTHER_COLUMNS_FIELD: &str = "find-similar-other-columns";

fn looks_like_id(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "id" || lower.ends_with("_id")
}

fn pick_id_column(b: &Begin<'_>) -> Option<String> {
    if let Some(col) = b.columns.iter().find(|c| looks_like_id(c)) {
        return Some(col.clone());
    }
    if !b.facts.is_empty() {
        if let Some(col) = b.columns.iter().find(|c| !is_numeric_column(b, c)) {
            return Some(col.clone());
        }
    }
    b.columns.first().cloned()
}

fn pick_feature_columns(b: &Begin<'_>, id_col: &str) -> Vec<String> {
    let mut chosen = Vec::new();
    let numeric: Vec<&String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .collect();
    if !numeric.is_empty() {
        if let Some(cur) = b.column {
            if let Some(exact) = numeric
                .iter()
                .find(|c| c.eq_ignore_ascii_case(cur) && !c.eq_ignore_ascii_case(id_col))
            {
                chosen.push((*exact).clone());
            }
        }
        for col in &numeric {
            if !col.eq_ignore_ascii_case(id_col)
                && !chosen.iter().any(|c| c.eq_ignore_ascii_case(col))
            {
                chosen.push((*col).clone());
                if chosen.len() >= INITIAL_FEATURE_CAP {
                    break;
                }
            }
        }
        if chosen.is_empty() {
            chosen.push(numeric[0].clone());
        }
        return chosen;
    }
    if let Some(cur) = b.column {
        if let Some(exact) = b
            .columns
            .iter()
            .find(|c| c.eq_ignore_ascii_case(cur) && !c.eq_ignore_ascii_case(id_col))
        {
            chosen.push(exact.clone());
        }
    }
    if chosen.is_empty() {
        if let Some(other) = b.columns.iter().find(|c| !c.eq_ignore_ascii_case(id_col)) {
            chosen.push(other.clone());
        } else if let Some(first) = b.columns.first() {
            chosen.push(first.clone());
        }
    }
    chosen
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("find-similar")))?;
    let id_col = pick_id_column(b).ok_or_else(|| {
        format!(
            "{} needs at least one column.",
            super::title("find-similar")
        )
    })?;
    let features = pick_feature_columns(b, &id_col);
    let mut draft = Draft::empty("find-similar");
    draft.on = Some(table.to_string());
    draft.set("id_column", id_col);
    draft.set("columns", format_column_list(&features));
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("nearest")
}

fn metric_of(draft: &Draft) -> &str {
    draft
        .value("metric")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("euclidean")
}

fn vector_on(draft: &Draft) -> bool {
    draft
        .value("vector")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}

fn other_table_of(draft: &Draft) -> Option<&str> {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "other")
        .map(|(_, table)| table.as_str())
        .filter(|t| !t.trim().is_empty())
}

/// Switch `mode`, clearing `k` when entering `pairwise`
/// (`mode_and_vector_switches_clear_forbidden_arguments`).
fn set_mode(draft: &mut Draft, mode: &str) {
    if mode == "nearest" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
        draft.set("k", String::new());
    }
}

/// Toggle `vector` mode, trimming `columns` (and `other_columns`) to one
/// column when enabled (`mode_and_vector_switches_clear_forbidden_arguments`).
fn set_vector(draft: &mut Draft, on: bool) {
    if on {
        draft.set("vector", "true".to_string());
        let cols = parse_column_list(draft.value("columns").unwrap_or_default());
        if cols.len() > 1 {
            draft.set("columns", format_column_list(&cols[..1]));
        }
        let other_cols = parse_column_list(draft.value("other_columns").unwrap_or_default());
        if other_cols.len() > 1 {
            draft.set("other_columns", format_column_list(&other_cols[..1]));
        }
    } else {
        draft.set("vector", String::new());
    }
}

/// Reconcile `other_columns` against the base `columns` and candidate table
/// `their_cols`. When `other` holds the base feature names, `other_columns` is
/// left blank so arc matches by name; otherwise base features map to matching
/// candidate names first and remaining slots fill from unused non-ID candidate
/// columns (excluding columns known from `b.facts` to be non-numeric). When
/// `allow_narrow_base` is true and the candidate lacks enough columns, base
/// `columns` narrows to shared features so the preview stays live; when nothing
/// is shared (or `allow_narrow_base` is false), `other_columns` clears so the
/// form shows the pick-count note
/// (`selecting_and_clearing_other_table_syncs_other_columns`).
fn sync_other_columns(
    draft: &mut Draft,
    their_cols: &[String],
    b: &Begin<'_>,
    allow_narrow_base: bool,
) {
    let cols = parse_column_list(draft.value("columns").unwrap_or_default());
    if their_cols.is_empty() || cols.is_empty() {
        draft.set("other_columns", String::new());
        return;
    }
    let effective_other_id = draft
        .value("other_id_column")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .or_else(|| draft.value("id_column"))
        .unwrap_or_default()
        .to_string();
    let all_present = cols
        .iter()
        .all(|c| their_cols.iter().any(|t| t.eq_ignore_ascii_case(c)));
    if all_present {
        draft.set("other_columns", String::new());
        return;
    }
    let mut mapped: Vec<Option<String>> = vec![None; cols.len()];
    let mut used: Vec<String> = if effective_other_id.is_empty() {
        Vec::new()
    } else {
        vec![effective_other_id.clone()]
    };
    for (idx, base_col) in cols.iter().enumerate() {
        if let Some(exact) = their_cols.iter().find(|t| {
            t.eq_ignore_ascii_case(base_col) && !used.iter().any(|u| u.eq_ignore_ascii_case(t))
        }) {
            mapped[idx] = Some(exact.clone());
            used.push(exact.clone());
        }
    }
    let known_non_numeric = |col: &str| {
        b.facts
            .iter()
            .find(|f| f.column.eq_ignore_ascii_case(col))
            .is_some_and(|f| !super::form::is_numeric_storage(&f.storage))
    };
    let pool: Vec<String> = their_cols
        .iter()
        .filter(|t| !used.iter().any(|u| u.eq_ignore_ascii_case(t)) && !known_non_numeric(t))
        .cloned()
        .collect();
    let mut pool_iter = pool.into_iter();
    for slot in &mut mapped {
        if slot.is_none() {
            if let Some(next) = pool_iter.next() {
                *slot = Some(next);
            }
        }
    }
    if mapped.iter().all(Option::is_some) {
        let chosen: Vec<String> = mapped.into_iter().flatten().collect();
        draft.set("other_columns", format_column_list(&chosen));
        return;
    }
    if allow_narrow_base {
        let mut shared: Vec<String> = cols
            .iter()
            .filter(|c| {
                their_cols.iter().any(|t| {
                    t.eq_ignore_ascii_case(c) && !t.eq_ignore_ascii_case(&effective_other_id)
                })
            })
            .cloned()
            .collect();
        if !shared.is_empty() {
            if vector_on(draft) {
                shared.truncate(1);
            }
            draft.set("columns", format_column_list(&shared));
            draft.set("other_columns", String::new());
            return;
        }
    }
    draft.set("other_columns", String::new());
}

/// Select or clear the optional `other` candidate table. Clearing `other`
/// clears `other_id_column` and `other_columns`, which arc refuses without
/// `other` (`selecting_and_clearing_other_table_syncs_other_columns`).
fn set_other_table(draft: &mut Draft, other: Option<(&str, &[String])>, b: &Begin<'_>) {
    draft.reads.retain(|(role, _)| role != "other");
    match other {
        None => {
            draft.set("other_id_column", String::new());
            draft.set("other_columns", String::new());
        }
        Some((name, their_cols)) => {
            draft.reads.push(("other".to_string(), name.to_string()));
            let id_col = draft.value("id_column").unwrap_or_default();
            if their_cols.is_empty() {
                draft.set("other_id_column", String::new());
                draft.set("other_columns", String::new());
                return;
            }
            if their_cols.iter().any(|c| c.eq_ignore_ascii_case(id_col)) {
                draft.set("other_id_column", String::new());
            } else {
                let chosen_id = their_cols
                    .iter()
                    .find(|c| looks_like_id(c))
                    .unwrap_or(&their_cols[0])
                    .clone();
                draft.set("other_id_column", chosen_id);
            }
            sync_other_columns(draft, their_cols, b, true);
        }
    }
}

fn current_other_cols<'a>(draft: &Draft, cx: &'a FormCx<'_>) -> &'a [String] {
    let Some(other_name) = other_table_of(draft) else {
        return &[];
    };
    cx.other_tables
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(other_name))
        .map_or(&[][..], |(_, c)| c.as_slice())
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "find-similar-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METRIC");
        let metric = metric_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &METRICS, &metric) {
            if chosen == "euclidean" {
                draft.set("metric", String::new());
            } else {
                draft.set("metric", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ID COLUMN");
        let id_now = draft.value("id_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "find-similar-id-col",
            cx.begin.columns,
            id_now.as_deref(),
            None,
        ) {
            draft.set("id_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        let is_vec = vector_on(draft);
        if let Some(next) = bool_toggle(ui, cx, "Single vector / list column", is_vec) {
            set_vector(draft, next);
            let their_cols = current_other_cols(draft, cx);
            if !their_cols.is_empty() {
                sync_other_columns(draft, their_cols, cx.begin, false);
            }
            changed = true;
        }

        let is_vec_now = vector_on(draft);
        ui.add_space(spacing::SPACE_2);
        if is_vec_now {
            caption(ui, cx, "VECTOR COLUMN");
            let current = parse_column_list(draft.value("columns").unwrap_or_default())
                .into_iter()
                .next();
            if let Some(Some(col)) = column_single_select(
                ui,
                cx,
                "find-similar-vector-col",
                cx.begin.columns,
                current.as_deref(),
                None,
            ) {
                draft.set("columns", format_column_list(&[col]));
                let their_cols = current_other_cols(draft, cx);
                if !their_cols.is_empty() {
                    sync_other_columns(draft, their_cols, cx.begin, false);
                }
                changed = true;
            }
        } else {
            caption(ui, cx, "FEATURE COLUMNS");
            let selected = parse_column_list(draft.value("columns").unwrap_or_default());
            if let Some(col) = column_checklist(
                ui,
                cx,
                "find-similar-feature-cols",
                cx.begin.columns,
                &selected,
            ) {
                let before = draft.value("columns").unwrap_or_default().to_string();
                draft.set("columns", toggle_in_pick_order(&before, &col));
                let their_cols = current_other_cols(draft, cx);
                if !their_cols.is_empty() {
                    sync_other_columns(draft, their_cols, cx.begin, false);
                }
                changed = true;
            }
        }

        if mode_of(draft) == "nearest" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TOP K MATCHES");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "k",
                    id: K_FIELD,
                    prefix: "k =",
                    suffix: "per row",
                    hint: "5",
                    bounds: (1, 1_000),
                },
            ) {
                draft.set("k", next);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "THRESHOLD (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "threshold",
            THRESHOLD_FIELD,
            "optional score cutoff",
        ) {
            draft.set("threshold", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SCORE COLUMN");
        if let Some(text) = text_field(ui, draft, "score_column", SCORE_COLUMN_FIELD, "score") {
            draft.set("score_column", text);
            changed = true;
        }

        // Optional candidate table comparison (`other`).
        let base_table = draft.on.as_deref().unwrap_or_default();
        let candidates: Vec<&(String, Vec<String>)> = cx
            .other_tables
            .iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case(base_table))
            .collect();
        let current_other = other_table_of(draft).map(str::to_string);
        if !candidates.is_empty() || current_other.is_some() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "COMPARE AGAINST (OPTIONAL)");
            let names: Vec<String> = candidates.iter().map(|(n, _)| n.clone()).collect();
            if let Some(picked) = column_single_select(
                ui,
                cx,
                "find-similar-other-table",
                &names,
                current_other.as_deref(),
                Some("(same table)"),
            ) {
                match picked {
                    None => set_other_table(draft, None, cx.begin),
                    Some(name) => {
                        let cols = candidates
                            .iter()
                            .find(|(n, _)| n.eq_ignore_ascii_case(&name))
                            .map_or(&[][..], |(_, c)| c.as_slice());
                        set_other_table(draft, Some((&name, cols)), cx.begin);
                    }
                }
                changed = true;
            }
        }

        if let Some(other_name) = other_table_of(draft).map(str::to_string) {
            let other_cols: Vec<String> = cx
                .other_tables
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&other_name))
                .map(|(_, c)| c.clone())
                .unwrap_or_default();
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "CANDIDATE ID COLUMN (OPTIONAL)");
            if other_cols.is_empty() {
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "other_id_column",
                    OTHER_ID_FIELD,
                    "blank uses id_column",
                ) {
                    draft.set("other_id_column", text);
                    changed = true;
                }
            } else {
                let cur = draft
                    .value("other_id_column")
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_string);
                if let Some(picked) = column_single_select(
                    ui,
                    cx,
                    "find-similar-other-id-select",
                    &other_cols,
                    cur.as_deref(),
                    Some("(same as id_column)"),
                ) {
                    draft.set("other_id_column", picked.unwrap_or_default());
                    changed = true;
                }
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "CANDIDATE FEATURE COLUMNS (OPTIONAL)");
            let base_cols = parse_column_list(draft.value("columns").unwrap_or_default());
            let selected_other =
                parse_column_list(draft.value("other_columns").unwrap_or_default());
            let count_mismatch =
                !selected_other.is_empty() && selected_other.len() != base_cols.len();
            let missing_on_other = !other_cols.is_empty()
                && selected_other.is_empty()
                && base_cols
                    .iter()
                    .any(|c| !other_cols.iter().any(|t| t.eq_ignore_ascii_case(c)));
            if count_mismatch || missing_on_other {
                note(
                    ui,
                    cx,
                    &format!(
                        "Pick {} matching candidate column(s) in order.",
                        base_cols.len()
                    ),
                );
            } else {
                note(ui, cx, "Leave blank to match the same column names.");
            }
            if other_cols.is_empty() {
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "other_columns",
                    OTHER_COLUMNS_FIELD,
                    "blank uses columns",
                ) {
                    draft.set("other_columns", text);
                    changed = true;
                }
            } else {
                let selected = parse_column_list(draft.value("other_columns").unwrap_or_default());
                if let Some(col) = column_checklist(
                    ui,
                    cx,
                    "find-similar-other-cols-select",
                    &other_cols,
                    &selected,
                ) {
                    let before = draft.value("other_columns").unwrap_or_default().to_string();
                    draft.set("other_columns", toggle_in_pick_order(&before, &col));
                    changed = true;
                }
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
    long_name: "find-similar",
    verb: "find-similar",
    stage: Stage::Model,
    icon: "chart-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "similar",
        from: By::Nothing,
        with_by: false,
    },
};

/// `find-similar`'s slot.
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
            long_name: "find-similar".to_string(),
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
    fn mode_and_vector_switches_clear_forbidden_arguments() {
        let cols: Vec<String> = ["city", "house_age", "rooms", "population"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "DOUBLE"),
            test_fact("rooms", "DOUBLE"),
            test_fact("population", "BIGINT"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("rooms"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("id_column"), Some("city"));
        assert_eq!(draft.value("columns"), Some("rooms, house_age, population"));

        draft.set("k", "3".to_string());
        set_mode(&mut draft, "pairwise");
        assert_eq!(draft.value("mode"), Some("pairwise"));
        assert_eq!(draft.value("k"), Some(""));

        set_vector(&mut draft, true);
        assert_eq!(draft.value("vector"), Some("true"));
        assert_eq!(draft.value("columns"), Some("rooms"));
    }

    #[test]
    fn selecting_and_clearing_other_table_syncs_other_columns() {
        let cols: Vec<String> = ["city", "house_age", "rooms"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "DOUBLE"),
            test_fact("rooms", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = Draft::empty("find-similar");
        draft.on = Some("housing".to_string());
        draft.set("id_column", "city".to_string());
        draft.set("columns", "house_age, rooms".to_string());

        // Candidate ID column (`ref_id`) is excluded from `other_columns`, and
        // same-named features (`house_age`) stay aligned in their slot.
        let their_cols: Vec<String> = ["ref_id", "size", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        set_other_table(&mut draft, Some(("candidates", &their_cols)), &b);
        assert_eq!(
            draft.reads,
            vec![("other".to_string(), "candidates".to_string())]
        );
        assert_eq!(draft.value("other_id_column"), Some("ref_id"));
        assert_eq!(draft.value("other_columns"), Some("house_age, size"));

        // When candidate is narrower than base but shares a subset of base
        // features (`house_age`), narrow `columns` to the shared features and
        // clear `other_columns` so the preview stays live.
        let narrow_shared: Vec<String> = ["city", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        set_other_table(&mut draft, Some(("narrow_shared", &narrow_shared)), &b);
        assert_eq!(draft.value("columns"), Some("house_age"));
        assert_eq!(draft.value("other_id_column"), Some(""));
        assert_eq!(draft.value("other_columns"), Some(""));

        // When candidate shares no base features and has too few non-ID columns
        // to cover `columns`, leave `other_columns` empty for the guidance note.
        draft.set("columns", "house_age, rooms".to_string());
        let narrow_disjoint: Vec<String> = ["ref_id", "only_x"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        set_other_table(&mut draft, Some(("narrow_disjoint", &narrow_disjoint)), &b);
        assert_eq!(draft.value("columns"), Some("house_age, rooms"));
        assert_eq!(draft.value("other_id_column"), Some("ref_id"));
        assert_eq!(draft.value("other_columns"), Some(""));

        // Changing base `columns` after picking a candidate re-syncs
        // `other_columns` (or clears it when the candidate has fewer columns)
        // without narrowing the analyst's chosen base features.
        set_other_table(&mut draft, Some(("candidates", &their_cols)), &b);
        assert_eq!(draft.value("other_columns"), Some("house_age, size"));
        draft.set("columns", "house_age".to_string());
        sync_other_columns(&mut draft, &their_cols, &b, false);
        assert_eq!(draft.value("other_columns"), Some(""));
        draft.set("columns", "house_age, rooms, extra".to_string());
        sync_other_columns(&mut draft, &their_cols, &b, false);
        assert_eq!(draft.value("columns"), Some("house_age, rooms, extra"));
        assert_eq!(draft.value("other_columns"), Some(""));

        set_other_table(&mut draft, None, &b);
        assert!(draft.reads.is_empty());
        assert_eq!(draft.value("other_id_column"), Some(""));
        assert_eq!(draft.value("other_columns"), Some(""));
    }
}
