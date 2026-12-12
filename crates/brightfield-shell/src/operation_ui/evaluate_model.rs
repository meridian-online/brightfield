//! `evaluate-model` in the window: evaluate predictions against actual
//! outcomes with classification metrics, a confusion matrix, regression error
//! metrics, or a ROC and lift curve, asked in a form in the inspector's
//! Operation section.
//!
//! It starts from `q` on a cell, from "Evaluate a model" on a column header's
//! menu, from the Model ribbon tab, or from the palette. It opens in
//! `classification` mode with disjoint `actual_column` and `predicted_column`
//! picks, so the preview runs live on any two-column table and Enter keeps the
//! step (`<table>_evaluated`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, parse_column_list,
    remove_from_list, scroll_form, text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const TASKS: [(&str, &str); 4] = [
    ("classification", "classification"),
    ("confusion_matrix", "confusion matrix"),
    ("regression", "regression"),
    ("roc_curve", "ROC curve"),
];

/// The id of the form's `positive_label` text field.
pub const POSITIVE_LABEL_FIELD: &str = "evaluate-model-positive-label";

fn looks_like_actual(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("actual")
        || lower.contains("true")
        || lower.contains("label")
        || lower.contains("target")
        || lower == "y"
}

fn looks_like_predicted(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("pred")
        || lower.contains("score")
        || lower == "yhat"
        || lower == "y_hat"
        || lower.ends_with("_hat")
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("evaluate-model")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("evaluate-model")
        ));
    }
    // Exclude prediction-named columns from actual candidates so tables like
    // `[predicted_label, actual_label]` do not swap roles
    // (`predicted_label_and_chat_channel_do_not_swap_roles`).
    let actual = b
        .columns
        .iter()
        .find(|c| looks_like_actual(c) && !looks_like_predicted(c))
        .or_else(|| {
            b.column.and_then(|cur| {
                b.columns
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case(cur) && !looks_like_predicted(c))
            })
        })
        .or_else(|| b.columns.iter().find(|c| !looks_like_predicted(c)))
        .unwrap_or(&b.columns[0])
        .clone();
    let predicted = b
        .columns
        .iter()
        .find(|c| looks_like_predicted(c) && !c.eq_ignore_ascii_case(&actual))
        .or_else(|| {
            b.column.and_then(|cur| {
                b.columns
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case(cur) && !c.eq_ignore_ascii_case(&actual))
            })
        })
        .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(&actual)))
        .cloned()
        .unwrap_or_else(|| b.columns[1].clone());

    let mut draft = Draft::empty("evaluate-model");
    draft.on = Some(table.to_string());
    draft.set("actual_column", actual);
    draft.set("predicted_column", predicted);
    Ok(draft)
}

fn task_of(draft: &Draft) -> &str {
    draft
        .value("task")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("classification")
}

/// Switch `task`, clearing `positive_label` on `confusion_matrix` and
/// `regression`, and clearing `group_by` while seeding `positive_label` on
/// `roc_curve` (`task_switches_clear_incompatible_arguments`).
fn set_task(draft: &mut Draft, task: &str) {
    if task == "classification" {
        draft.set("task", String::new());
    } else {
        draft.set("task", task.to_string());
    }
    match task {
        "confusion_matrix" | "regression" => {
            draft.set("positive_label", String::new());
        }
        "roc_curve" => {
            draft.set("group_by", String::new());
            if draft
                .value("positive_label")
                .is_none_or(|v| v.trim().is_empty())
            {
                draft.set("positive_label", "1".to_string());
            }
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "evaluate-model-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TASK");
        let task = task_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &TASKS, &task) {
            set_task(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ACTUAL COLUMN");
        let actual_now = draft.value("actual_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "evaluate-model-actual",
            cx.begin.columns,
            actual_now.as_deref(),
            None,
        ) {
            let prev = actual_now.unwrap_or_default();
            if draft
                .value("predicted_column")
                .is_some_and(|p| p.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("predicted_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("actual_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PREDICTED COLUMN");
        let pred_now = draft.value("predicted_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "evaluate-model-predicted",
            cx.begin.columns,
            pred_now.as_deref(),
            None,
        ) {
            let prev = pred_now.unwrap_or_default();
            if draft
                .value("actual_column")
                .is_some_and(|a| a.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("actual_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("predicted_column", col);
            changed = true;
        }

        let task_now = task_of(draft).to_string();
        if matches!(task_now.as_str(), "classification" | "roc_curve") {
            ui.add_space(spacing::SPACE_4);
            caption(
                ui,
                cx,
                if task_now == "roc_curve" {
                    "POSITIVE LABEL"
                } else {
                    "POSITIVE LABEL (OPTIONAL)"
                },
            );
            let hint = if task_now == "roc_curve" {
                "required, e.g. 1 or yes"
            } else {
                "optional, for binary precision/recall"
            };
            if let Some(text) = text_field(ui, draft, "positive_label", POSITIVE_LABEL_FIELD, hint)
            {
                draft.set("positive_label", text);
                changed = true;
            }
        }

        if task_now != "roc_curve" {
            let actual = draft.value("actual_column").unwrap_or_default().to_string();
            let pred = draft
                .value("predicted_column")
                .unwrap_or_default()
                .to_string();
            let available: Vec<String> = cx
                .begin
                .columns
                .iter()
                .filter(|c| !c.eq_ignore_ascii_case(&actual) && !c.eq_ignore_ascii_case(&pred))
                .cloned()
                .collect();
            if !available.is_empty() {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "GROUP BY (OPTIONAL)");
                let selected = parse_column_list(draft.value("group_by").unwrap_or_default());
                if let Some(col) =
                    column_checklist(ui, cx, "evaluate-model-group-by", &available, &selected)
                {
                    let before = draft.value("group_by").unwrap_or_default().to_string();
                    draft.set(
                        "group_by",
                        toggle_in_table_order(&before, &col, cx.begin.columns),
                    );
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
    long_name: "evaluate-model",
    verb: "evaluate-model",
    stage: Stage::Model,
    icon: "check",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "evaluated",
        from: By::Nothing,
        with_by: false,
    },
};

/// `evaluate-model`'s slot.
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
            long_name: "evaluate-model".to_string(),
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
    fn task_switches_clear_incompatible_arguments() {
        let cols: Vec<String> = ["fold", "actual_y", "pred_score"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("scores"),
            column: Some("fold"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("actual_column"), Some("actual_y"));
        assert_eq!(draft.value("predicted_column"), Some("pred_score"));

        draft.set("group_by", "fold".to_string());
        set_task(&mut draft, "roc_curve");
        assert_eq!(draft.value("task"), Some("roc_curve"));
        assert_eq!(draft.value("group_by"), Some(""));
        assert_eq!(draft.value("positive_label"), Some("1"));

        set_task(&mut draft, "regression");
        assert_eq!(draft.value("task"), Some("regression"));
        assert_eq!(draft.value("positive_label"), Some(""));
    }

    #[test]
    fn predicted_label_and_chat_channel_do_not_swap_roles() {
        let d = desc();
        let q = |s: &str| s.to_string();

        let cols: Vec<String> = ["predicted_label", "actual_label"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("scores"),
            column: Some("predicted_label"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("actual_column"), Some("actual_label"));
        assert_eq!(draft.value("predicted_column"), Some("predicted_label"));

        let chat_cols: Vec<String> = ["chat_channel", "what_if", "actual_y", "prediction"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("scores"),
            column: Some("chat_channel"),
            columns: &chat_cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with chat_channel");
        assert_eq!(draft.value("actual_column"), Some("actual_y"));
        assert_eq!(draft.value("predicted_column"), Some("prediction"));

        let hat_cols: Vec<String> = ["y_hat", "y"].iter().map(|c| (*c).to_string()).collect();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("scores"),
            column: None,
            columns: &hat_cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with y_hat");
        assert_eq!(draft.value("actual_column"), Some("y"));
        assert_eq!(draft.value("predicted_column"), Some("y_hat"));
    }
}
