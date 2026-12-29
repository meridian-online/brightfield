//! `train-linear-model` in the window: train a linear regression, logistic
//! regression, or Gaussian naive Bayes classifier, keeping the fitted model as
//! a table of parameters (`algorithm`, `target`, `target_type`, `class`,
//! `feature`, `parameter`, `value`, `library`, `library_version`), asked in a
//! form in the inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu. It opens on a live-previewable target and numeric feature
//! list (defaulting to `linear_regression` for numeric targets and
//! `naive_bayes` for non-numeric targets), keeps `target_column` disjoint from
//! `features`, and keeps on Enter (`<table>_model_<target>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, format_column_list,
    is_numeric_column, note, parse_column_list, remove_from_list, scroll_form,
    toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const ALGORITHMS: [(&str, &str); 3] = [
    ("linear_regression", "linear regression"),
    ("logistic_regression", "logistic regression"),
    ("naive_bayes", "naive Bayes"),
];

const INITIAL_FEATURE_CAP: usize = 4;

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("train-linear-model")
        )
    })?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("train-linear-model")
        ));
    }
    let numeric: Vec<&String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .collect();
    let target = b
        .column
        .map(str::to_string)
        .or_else(|| numeric.first().map(|c| (*c).clone()))
        .unwrap_or_else(|| b.columns[0].clone());
    let target_is_categorical = !b.facts.is_empty() && !is_numeric_column(b, &target);

    let mut features: Vec<String> = numeric
        .iter()
        .filter(|c| !c.eq_ignore_ascii_case(&target))
        .take(INITIAL_FEATURE_CAP)
        .map(|c| (*c).clone())
        .collect();
    if features.is_empty() {
        features = b
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&target))
            .take(INITIAL_FEATURE_CAP)
            .cloned()
            .collect();
    }

    let mut draft = Draft::empty("train-linear-model");
    draft.on = Some(table.to_string());
    draft.set("target_column", target);
    draft.set("features", format_column_list(&features));
    if target_is_categorical {
        draft.set("algorithm", "naive_bayes".to_string());
    }
    Ok(draft)
}

fn algorithm_of(draft: &Draft) -> &str {
    draft
        .value("algorithm")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("linear_regression")
}

/// Switch `algorithm`, clearing the field when returning to arc's default
/// (`linear_regression`) (`algorithm_switch_omits_default_and_target_stays_disjoint_from_features`).
fn set_algorithm(draft: &mut Draft, algorithm: &str) {
    if algorithm == "linear_regression" {
        draft.set("algorithm", String::new());
    } else {
        draft.set("algorithm", algorithm.to_string());
    }
}

/// Set `target_column` and drop it from `features` so the two stay disjoint
/// (`algorithm_switch_omits_default_and_target_stays_disjoint_from_features`).
fn set_target_column(draft: &mut Draft, col: String) {
    let feats = draft.value("features").unwrap_or_default().to_string();
    draft.set("features", remove_from_list(&feats, &col));
    draft.set("target_column", col);
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "train-linear-model-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ALGORITHM");
        let algorithm = algorithm_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &ALGORITHMS, &algorithm) {
            set_algorithm(draft, chosen);
            changed = true;
        }
        note(
            ui,
            cx,
            "For softmax regression or a linear SVM, use Train a softmax regression or linear SVM with scikit-learn.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TARGET COLUMN");
        let target_now = draft.value("target_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "train-linear-model-target",
            cx.begin.columns,
            target_now.as_deref(),
            None,
        ) {
            set_target_column(draft, col);
            changed = true;
        }

        let target = draft.value("target_column").unwrap_or_default().to_string();
        let available: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&target))
            .cloned()
            .collect();
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FEATURE COLUMNS");
        note(
            ui,
            cx,
            "Numeric columns the model learns from. Encode categories first if needed.",
        );
        let selected = parse_column_list(draft.value("features").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "train-linear-model-features", &available, &selected)
        {
            let before = draft.value("features").unwrap_or_default().to_string();
            draft.set("features", toggle_in_pick_order(&before, &col));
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
    long_name: "train-linear-model",
    verb: "train-linear-model",
    stage: Stage::Model,
    icon: "chart-line",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "model",
        from: By::Name("target_column"),
        with_by: false,
    },
};

/// `train-linear-model`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::{empty_description, test_fact};
    use super::*;

    #[test]
    fn begin_uses_naive_bayes_for_categorical_target_and_linear_for_numeric() {
        let cols: Vec<String> = ["species", "sepal_len", "petal_len"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("species", "VARCHAR"),
            test_fact("sepal_len", "DOUBLE"),
            test_fact("petal_len", "DOUBLE"),
        ];
        let d = empty_description("train-linear-model");
        let q = |s: &str| s.to_string();

        let cat = begin(&Begin {
            start: Start::Cell,
            table: Some("iris"),
            column: Some("species"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("categorical target begins");
        assert_eq!(cat.value("target_column"), Some("species"));
        assert_eq!(cat.value("features"), Some("sepal_len, petal_len"));
        assert_eq!(cat.value("algorithm"), Some("naive_bayes"));

        let num = begin(&Begin {
            start: Start::Cell,
            table: Some("iris"),
            column: Some("sepal_len"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("numeric target begins");
        assert_eq!(num.value("target_column"), Some("sepal_len"));
        assert_eq!(num.value("features"), Some("petal_len"));
        assert_eq!(num.value("algorithm"), None);
    }

    #[test]
    fn algorithm_switch_omits_default_and_target_stays_disjoint_from_features() {
        let mut draft = Draft::empty("train-linear-model");
        draft.set("target_column", "y".to_string());
        draft.set("features", "x1, x2".to_string());

        set_algorithm(&mut draft, "logistic_regression");
        assert_eq!(draft.value("algorithm"), Some("logistic_regression"));
        set_algorithm(&mut draft, "linear_regression");
        assert_eq!(draft.value("algorithm"), Some(""));

        set_target_column(&mut draft, "x1".to_string());
        assert_eq!(draft.value("target_column"), Some("x1"));
        assert_eq!(draft.value("features"), Some("x2"));
    }
}
