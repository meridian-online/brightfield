//! `classify-neighbours` in the window: k-nearest-neighbour classification or
//! regression against a labelled training table picked in the spine, asked in
//! a form in the inspector's Operation section.
//!
//! It starts from `]` on a cell, from "Classify by nearest neighbours" on a
//! column header's menu, from the Model ribbon tab, or from the palette, and
//! each opens the spine pick first for the required `train` role. Once a
//! training table is taken, `begin` proposes `label_column` on `train` and
//! disjoint numeric `features` (plus `train_features` if names differ), so the
//! preview runs live at once and Enter keeps the step
//! (`<table>_classified_<train>`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_checklist, column_single_select, format_column_list,
    is_numeric_column, note, parse_column_list, remove_from_list, scroll_form, stepped_int_field,
    text_field, toggle_in_pick_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const TASKS: [(&str, &str); 2] = [("classify", "classify"), ("regress", "regress")];

const METRICS: [(&str, &str); 2] = [
    ("euclidean", "euclidean"),
    ("cosine_distance", "cosine dist"),
];

const WEIGHTS: [(&str, &str); 2] = [("uniform", "uniform"), ("distance", "inverse distance")];

const INITIAL_FEATURE_CAP: usize = 4;

/// The id of the form's `k` stepped integer field.
pub const K_FIELD: &str = "classify-neighbours-k";

/// The id of the form's `prediction_column` text field.
pub const PREDICTION_COLUMN_FIELD: &str = "classify-neighbours-prediction-column";

/// The id of the form's `label_column` text field (fallback on correction when
/// `train`'s columns were not read through the spine pick).
pub const LABEL_COLUMN_FIELD: &str = "classify-neighbours-label-column";

/// The id of the form's `train_features` text field (fallback on correction).
pub const TRAIN_FEATURES_FIELD: &str = "classify-neighbours-train-features";

fn looks_like_label(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("label")
        || lower.contains("class")
        || lower.contains("target")
        || lower.contains("category")
        || lower == "y"
}

fn pick_label_column(b: &Begin<'_>, train_cols: &[String]) -> Option<String> {
    if train_cols.is_empty() {
        return None;
    }
    if let Some(col) = train_cols.iter().find(|c| looks_like_label(c)) {
        return Some(col.clone());
    }
    // Prefer a column unique to `train` (the target label absent from query rows).
    if let Some(col) = train_cols
        .iter()
        .find(|c| !b.columns.iter().any(|q| q.eq_ignore_ascii_case(c)))
    {
        return Some(col.clone());
    }
    // Otherwise prefer a non-numeric column on `train` (using shared facts).
    if !b.facts.is_empty() {
        if let Some(col) = train_cols.iter().find(|c| !is_numeric_column(b, c)) {
            return Some(col.clone());
        }
    }
    // Fall back to the last column so earlier columns stay available as features.
    train_cols.last().cloned()
}

fn pick_features(
    b: &Begin<'_>,
    train_cols: &[String],
    label_col: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let is_label = |c: &str| label_col.is_some_and(|l| l.eq_ignore_ascii_case(c));
    let in_train = |c: &str| train_cols.iter().any(|t| t.eq_ignore_ascii_case(c));

    // 1. Shared numeric columns excluding `label_column`.
    let shared_numeric: Vec<String> = b
        .columns
        .iter()
        .filter(|c| in_train(c) && !is_label(c) && is_numeric_column(b, c))
        .take(INITIAL_FEATURE_CAP)
        .cloned()
        .collect();
    if !shared_numeric.is_empty() {
        return (shared_numeric, Vec::new());
    }

    // 2. Shared columns excluding `label_column`.
    let shared: Vec<String> = b
        .columns
        .iter()
        .filter(|c| in_train(c) && !is_label(c))
        .take(INITIAL_FEATURE_CAP)
        .cloned()
        .collect();
    if !shared.is_empty() {
        return (shared, Vec::new());
    }

    // 3. No shared non-label columns: pick query numeric/first column and pair
    // with the first non-label column on `train` when available.
    let q_col = b
        .columns
        .iter()
        .find(|c| is_numeric_column(b, c))
        .or_else(|| {
            b.column
                .and_then(|cur| b.columns.iter().find(|c| c.eq_ignore_ascii_case(cur)))
        })
        .or_else(|| b.columns.first())
        .cloned();
    let features: Vec<String> = q_col.into_iter().collect();
    let train_features: Vec<String> = if features.is_empty() {
        Vec::new()
    } else {
        train_cols
            .iter()
            .find(|c| !is_label(c))
            .cloned()
            .into_iter()
            .collect()
    };
    (features, train_features)
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("classify-neighbours")
        )
    })?;
    let (train, train_cols) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a training table, picked in the sidebar.",
            super::title("classify-neighbours")
        )
    })?;
    let mut draft = Draft::empty("classify-neighbours");
    draft.on = Some(table.to_string());
    draft.reads = vec![("train".to_string(), train.clone())];

    let label = pick_label_column(b, train_cols);
    let (features, train_features) = pick_features(b, train_cols, label.as_deref());
    if !features.is_empty() {
        draft.set("features", format_column_list(&features));
    }
    if !train_features.is_empty() {
        draft.set("train_features", format_column_list(&train_features));
    }
    if let Some(lbl) = label {
        draft.set("label_column", lbl);
    }
    Ok(draft)
}

fn train_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "train")
        .map_or("", |(_, table)| table.as_str())
}

fn task_of(draft: &Draft) -> &str {
    draft
        .value("task")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("classify")
}

fn metric_of(draft: &Draft) -> &str {
    draft
        .value("metric")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("euclidean")
}

fn weights_of(draft: &Draft) -> &str {
    draft
        .value("weights")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("uniform")
}

/// Update `label_column` and keep it disjoint from `train_features`, or from
/// table-side `features` when `train_features` is blank and matches by name
/// (`changing_label_removes_it_from_matching_features`).
fn set_label_column(draft: &mut Draft, col: String) {
    let tf = draft
        .value("train_features")
        .unwrap_or_default()
        .to_string();
    if tf.trim().is_empty() {
        let feats = draft.value("features").unwrap_or_default().to_string();
        if !feats.trim().is_empty() {
            draft.set("features", remove_from_list(&feats, &col));
        }
    } else {
        draft.set("train_features", remove_from_list(&tf, &col));
    }
    draft.set("label_column", col);
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "classify-neighbours-form", |ui| {
        let train = train_of(draft).to_string();
        let train_cols: &[String] = cx
            .begin
            .taken
            .first()
            .map_or(&[][..], |(_, cols)| cols.as_slice());

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TRAINING TABLE");
        note(ui, cx, &train);

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TASK");
        let task = task_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &TASKS, &task) {
            if chosen == "classify" {
                draft.set("task", String::new());
            } else {
                draft.set("task", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FEATURE COLUMNS (TABLE)");
        let selected_features = parse_column_list(draft.value("features").unwrap_or_default());
        if let Some(col) = column_checklist(
            ui,
            cx,
            "classify-neighbours-features",
            cx.begin.columns,
            &selected_features,
        ) {
            let before = draft.value("features").unwrap_or_default().to_string();
            draft.set("features", toggle_in_pick_order(&before, &col));
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LABEL COLUMN (TRAIN)");
        if train_cols.is_empty() {
            if let Some(text) = text_field(
                ui,
                draft,
                "label_column",
                LABEL_COLUMN_FIELD,
                "target column on train",
            ) {
                draft.set("label_column", text);
                changed = true;
            }
        } else {
            let lbl_now = draft.value("label_column").map(str::to_string);
            if let Some(Some(col)) = column_single_select(
                ui,
                cx,
                "classify-neighbours-label",
                train_cols,
                lbl_now.as_deref(),
                None,
            ) {
                set_label_column(draft, col);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TRAIN FEATURES (OPTIONAL)");
        note(
            ui,
            cx,
            "Leave blank when column names match table features.",
        );
        if train_cols.is_empty() {
            if let Some(text) = text_field(
                ui,
                draft,
                "train_features",
                TRAIN_FEATURES_FIELD,
                "blank uses features",
            ) {
                draft.set("train_features", text);
                changed = true;
            }
        } else {
            let lbl = draft.value("label_column").unwrap_or_default().to_string();
            let avail: Vec<String> = train_cols
                .iter()
                .filter(|c| !c.eq_ignore_ascii_case(&lbl))
                .cloned()
                .collect();
            let selected_tf = parse_column_list(draft.value("train_features").unwrap_or_default());
            if let Some(col) = column_checklist(
                ui,
                cx,
                "classify-neighbours-train-features",
                &avail,
                &selected_tf,
            ) {
                let before = draft
                    .value("train_features")
                    .unwrap_or_default()
                    .to_string();
                draft.set("train_features", toggle_in_pick_order(&before, &col));
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NEIGHBOURS");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "k",
                id: K_FIELD,
                prefix: "k =",
                suffix: "neighbours",
                hint: "5",
                bounds: (1, 1_000),
            },
        ) {
            draft.set("k", next);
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
        caption(ui, cx, "WEIGHTS");
        let weights = weights_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &WEIGHTS, &weights) {
            if chosen == "uniform" {
                draft.set("weights", String::new());
            } else {
                draft.set("weights", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        let std_on = draft
            .value("standardise")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
        if let Some(next) = bool_toggle(ui, cx, "Standardise features (z-score)", std_on) {
            draft.set(
                "standardise",
                if next {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PREDICTION COLUMN");
        if let Some(text) = text_field(
            ui,
            draft,
            "prediction_column",
            PREDICTION_COLUMN_FIELD,
            "default predicted",
        ) {
            draft.set("prediction_column", text);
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
    long_name: "classify-neighbours",
    verb: "classify-neighbours",
    stage: Stage::Model,
    icon: "grid-dots",
    starts: &[
        Start::Spine { role: "train" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "classified",
        from: By::Read("train"),
        with_by: false,
    },
};

/// `classify-neighbours`' slot.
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
            long_name: "classify-neighbours".to_string(),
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
    fn begin_picks_train_label_and_shared_numeric_features() {
        let cols: Vec<String> = ["city", "house_age", "rooms"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "DOUBLE"),
            test_fact("rooms", "DOUBLE"),
        ];
        let taken = vec![(
            "labelled".to_string(),
            vec![
                "house_age".to_string(),
                "rooms".to_string(),
                "tier_label".to_string(),
            ],
        )];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Spine { role: "train" },
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(
            draft.reads,
            vec![("train".to_string(), "labelled".to_string())]
        );
        assert_eq!(draft.value("label_column"), Some("tier_label"));
        assert_eq!(draft.value("features"), Some("house_age, rooms"));
        assert_eq!(draft.value("train_features"), None);
    }

    #[test]
    fn changing_label_removes_it_from_matching_features() {
        let mut draft = Draft::empty("classify-neighbours");
        draft.set("label_column", "city".to_string());
        draft.set("features", "house_age, rooms".to_string());

        // When `train_features` is blank, matching is by name on `train`, so
        // choosing `house_age` as label removes it from `features`.
        set_label_column(&mut draft, "house_age".to_string());
        assert_eq!(draft.value("label_column"), Some("house_age"));
        assert_eq!(draft.value("features"), Some("rooms"));

        // When explicit `train_features` are set, remove from `train_features`
        // without altering table-side `features`.
        draft.set("features", "house_age, rooms".to_string());
        draft.set("train_features", "t_age, t_rooms".to_string());
        set_label_column(&mut draft, "t_age".to_string());
        assert_eq!(draft.value("label_column"), Some("t_age"));
        assert_eq!(draft.value("features"), Some("house_age, rooms"));
        assert_eq!(draft.value("train_features"), Some("t_rooms"));
    }
}
