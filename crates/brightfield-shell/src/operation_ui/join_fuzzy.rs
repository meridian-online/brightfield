//! `join-fuzzy` in the window: join two tables on approximate string
//! similarity or edit distance, with optional normalisation, blocking keys,
//! score column, and best-match selection, shaped in a form in the inspector's
//! Operation section.
//!
//! It starts from `z` on a cell, from "Join on approximate matches" on a
//! column header's menu, or from the palette, and each opens the spine's pick
//! first. Once a table is taken, `begin` picks a text column and a default
//! `0.8` Jaro-Winkler threshold so the preview runs at once; switching between
//! similarity and edit-distance metric families adjusts the threshold default.
//! Enter keeps the step (`<table>_fuzzy_joined_<other>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, is_numeric_column, list_contains,
    parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's field for the similarity or edit-distance threshold.
pub const THRESHOLD_FIELD: &str = "join-fuzzy-threshold";

/// The id of the form's field for the optional score column name.
pub const SCORE_COLUMN_FIELD: &str = "join-fuzzy-score-column";

/// The id of the form's field for the prefix on `other`'s columns.
pub const PREFIX_FIELD: &str = "join-fuzzy-prefix";

/// The id of the fallback text field for `right_column` when correcting.
pub const RIGHT_COLUMN_FIELD: &str = "join-fuzzy-right-column";

const METRICS: [(&str, &str); 5] = [
    ("jaro_winkler", "Jaro-Winkler"),
    ("jaro", "Jaro"),
    ("jaccard", "Jaccard"),
    ("levenshtein", "Levenshtein"),
    ("damerau_levenshtein", "Damerau-Levenshtein"),
];

const KINDS: [(&str, &str); 2] = [
    ("inner", "inner (matches only)"),
    ("left", "left (keep all rows)"),
];

const BEST_ONLY: [(&str, &str); 2] = [("false", "all matches"), ("true", "best match per row")];

const NORMALISE: [(&str, &str); 2] = [
    ("true", "trim, lowercase & strip accents"),
    ("false", "exact text"),
];

fn other_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "other")
        .map_or("", |(_, table)| table.as_str())
}

fn metric_of(draft: &Draft) -> &str {
    draft
        .value("metric")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("jaro_winkler")
}

fn is_edit_distance(metric: &str) -> bool {
    matches!(metric, "levenshtein" | "damerau_levenshtein")
}

fn shared_columns(mine: &[String], theirs: &[String]) -> Vec<String> {
    mine.iter()
        .filter(|col| list_contains(theirs, col))
        .cloned()
        .collect()
}

/// Switch `draft` to `metric` and keep `threshold` valid for the chosen metric
/// family (`[0, 1]` similarity vs non-negative integer edit distance).
fn switch_metric(draft: &mut Draft, metric: &str) {
    if metric == "jaro_winkler" {
        draft.set("metric", String::new());
    } else {
        draft.set("metric", metric.to_string());
    }
    let current = draft.value("threshold").unwrap_or_default().trim();
    if is_edit_distance(metric) {
        if current.parse::<u64>().is_err() {
            draft.set("threshold", "2".to_string());
        }
    } else {
        let valid_sim = current
            .parse::<f64>()
            .is_ok_and(|v| (0.0..=1.0).contains(&v));
        if !valid_sim {
            draft.set("threshold", "0.8".to_string());
        }
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("join-fuzzy")))?;
    let (other, theirs) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a second table, picked in the sidebar.",
            super::title("join-fuzzy")
        )
    })?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("join-fuzzy")
        ));
    }
    let is_text = |col: &str| b.facts.is_empty() || !is_numeric_column(b, col);
    let left_column = b
        .column
        .filter(|col| is_text(col))
        .or_else(|| {
            b.columns
                .iter()
                .map(String::as_str)
                .find(|col| is_text(col))
        })
        .or(b.column)
        .unwrap_or(&b.columns[0])
        .to_string();

    let mut draft = Draft::empty("join-fuzzy");
    draft.on = Some(table.to_string());
    draft.reads = vec![("other".to_string(), other.clone())];
    draft.set("left_column", left_column.clone());
    if !theirs.is_empty() && !list_contains(theirs, &left_column) {
        draft.set("right_column", theirs[0].clone());
    }
    draft.set("threshold", "0.8".to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let other = other_of(draft).to_string();
    let right_cols: Vec<String> = cx
        .begin
        .taken
        .first()
        .map(|(_, cols)| cols.clone())
        .unwrap_or_default();
    let shared = shared_columns(cx.begin.columns, &right_cols);

    scroll_form(ui, "join-fuzzy-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LEFT TEXT COLUMN");
        if let Some(Some(picked)) = column_single_select(
            ui,
            cx,
            "join-fuzzy-left-column",
            cx.begin.columns,
            draft.value("left_column"),
            None,
        ) {
            draft.set("left_column", picked);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, &format!("RIGHT TEXT COLUMN ({other})"));
        if right_cols.is_empty() {
            if let Some(text) = text_field(
                ui,
                draft,
                "right_column",
                RIGHT_COLUMN_FIELD,
                "same as left column",
            ) {
                draft.set("right_column", text);
                changed = true;
            }
        } else if let Some(picked) = column_single_select(
            ui,
            cx,
            "join-fuzzy-right-column-select",
            &right_cols,
            draft.value("right_column"),
            Some("same as left column"),
        ) {
            draft.set("right_column", picked.unwrap_or_default());
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METRIC");
        let metric = metric_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &METRICS, &metric) {
            switch_metric(draft, chosen);
            changed = true;
        }
        let metric = metric_of(draft).to_string();

        ui.add_space(spacing::SPACE_4);
        let (thresh_label, thresh_hint) = if is_edit_distance(&metric) {
            ("MAX EDIT DISTANCE (>= 0)", "2")
        } else {
            ("MIN SIMILARITY (0 TO 1)", "0.8")
        };
        caption(ui, cx, thresh_label);
        if let Some(text) = text_field(ui, draft, "threshold", THRESHOLD_FIELD, thresh_hint) {
            draft.set("threshold", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "JOIN KIND");
        let kind = match draft.value("kind").map(str::trim) {
            Some("left") => "left",
            _ => "inner",
        };
        if let Some(chosen) = choice_row(ui, &KINDS, kind) {
            if chosen == "inner" {
                draft.set("kind", String::new());
            } else {
                draft.set("kind", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "BEST MATCH ONLY");
        let best = match draft.value("best_only").map(str::trim) {
            Some("true") => "true",
            _ => "false",
        };
        if let Some(chosen) = choice_row(ui, &BEST_ONLY, best) {
            if chosen == "false" {
                draft.set("best_only", String::new());
            } else {
                draft.set("best_only", "true".to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEXT NORMALISATION");
        let norm = match draft.value("normalise").map(str::trim) {
            Some("false") => "false",
            _ => "true",
        };
        if let Some(chosen) = choice_row(ui, &NORMALISE, norm) {
            if chosen == "true" {
                draft.set("normalise", String::new());
            } else {
                draft.set("normalise", "false".to_string());
            }
            changed = true;
        }

        if !shared.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "BLOCKING KEYS (OPTIONAL)");
            let selected = parse_column_list(draft.value("block_by").unwrap_or_default());
            if let Some(col) = column_checklist(ui, cx, "join-fuzzy-block-by", &shared, &selected) {
                let before = draft.value("block_by").unwrap_or_default().to_string();
                draft.set("block_by", toggle_in_pick_order(&before, &col));
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SCORE COLUMN (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "score_column",
            SCORE_COLUMN_FIELD,
            "e.g. match_score",
        ) {
            draft.set("score_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ITS COLUMNS START WITH");
        let hint = format!("{other}_");
        if let Some(text) = text_field(ui, draft, "prefix", PREFIX_FIELD, &hint) {
            draft.set("prefix", text);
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
    long_name: "join-fuzzy",
    verb: "join-fuzzy",
    stage: Stage::Model,
    icon: "link",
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
        word: "fuzzy_joined",
        from: By::Read("other"),
        with_by: false,
    },
};

/// `join-fuzzy`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;
    use crate::operation_ui::form::test_fact;

    fn desc() -> OperationDescription {
        OperationDescription {
            long_name: "join-fuzzy".to_string(),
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
    fn begin_prefers_text_column_and_sets_default_threshold() {
        let mine = cols(&["house_age", "city"]);
        let facts = vec![
            test_fact("house_age", "BIGINT"),
            test_fact("city", "VARCHAR"),
        ];
        let taken = vec![("cities".to_string(), cols(&["city", "region"]))];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Spine { role: "other" },
            table: Some("housing"),
            column: Some("house_age"),
            columns: &mine,
            facts: &facts,
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("left_column"), Some("city"));
        assert_eq!(draft.value("right_column"), None);
        assert_eq!(draft.value("threshold"), Some("0.8"));
    }

    #[test]
    fn switch_metric_adjusts_threshold_across_metric_families() {
        let mut draft = Draft::empty("join-fuzzy");
        draft.set("threshold", "0.8".to_string());

        switch_metric(&mut draft, "levenshtein");
        assert_eq!(draft.value("metric"), Some("levenshtein"));
        assert_eq!(draft.value("threshold"), Some("2"));

        switch_metric(&mut draft, "jaro_winkler");
        assert_eq!(draft.value("metric"), Some(""));
        assert_eq!(draft.value("threshold"), Some("0.8"));
    }
}
