//! `fit-regression` in the window: fit an ordinary least-squares simple linear
//! regression (`y ~ x`) using DuckDB `regr_*` aggregates, returning summary
//! fit statistics or row predictions and residuals, optionally grouped, asked
//! in a form in the inspector's Operation section.
//!
//! It starts from `y` on a cell, from "Fit a regression" on a column header's
//! menu, from the Model ribbon tab, or from the palette. It opens in `summary`
//! mode with disjoint numeric `target_column` and `predictor_column` picks so
//! the preview runs live at once, clears `predicted_column` and
//! `residual_column` when returning to `summary`, and Enter keeps the step
//! (`<table>_regression_<target>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, is_numeric_column,
    parse_column_list, remove_from_list, scroll_form, text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const OUTPUTS: [(&str, &str); 2] = [("summary", "fit summary"), ("predict", "predict rows")];

/// The id of the form's `predicted_column` text field.
pub const PREDICTED_COLUMN_FIELD: &str = "fit-regression-predicted-column";

/// The id of the form's `residual_column` text field.
pub const RESIDUAL_COLUMN_FIELD: &str = "fit-regression-residual-column";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("fit-regression")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("fit-regression")
        ));
    }
    let numeric: Vec<&String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .collect();
    let target = if let Some(cur) = b.column {
        if b.facts.is_empty() || is_numeric_column(b, cur) {
            cur.to_string()
        } else {
            numeric
                .first()
                .map_or_else(|| cur.to_string(), |c| (*c).clone())
        }
    } else {
        numeric
            .first()
            .map_or_else(|| b.columns[0].clone(), |c| (*c).clone())
    };
    let predictor = numeric
        .iter()
        .find(|c| !c.eq_ignore_ascii_case(&target))
        .map(|c| (*c).clone())
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(&target))
                .cloned()
        })
        .unwrap_or_else(|| b.columns[1].clone());

    let mut draft = Draft::empty("fit-regression");
    draft.on = Some(table.to_string());
    draft.set("target_column", target);
    draft.set("predictor_column", predictor);
    Ok(draft)
}

fn output_of(draft: &Draft) -> &str {
    draft
        .value("output")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("summary")
}

/// Switch `output`, clearing `predicted_column` and `residual_column` in
/// `summary` mode where arc refuses them
/// (`switching_to_summary_clears_predict_columns`).
fn set_output(draft: &mut Draft, output: &str) {
    if output == "summary" {
        draft.set("output", String::new());
        draft.set("predicted_column", String::new());
        draft.set("residual_column", String::new());
    } else {
        draft.set("output", output.to_string());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "fit-regression-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT");
        let output = output_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &OUTPUTS, &output) {
            set_output(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TARGET COLUMN (Y)");
        let target_now = draft.value("target_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "fit-regression-target",
            cx.begin.columns,
            target_now.as_deref(),
            None,
        ) {
            let prev = target_now.unwrap_or_default();
            if draft
                .value("predictor_column")
                .is_some_and(|p| p.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("predictor_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("target_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PREDICTOR COLUMN (X)");
        let pred_now = draft.value("predictor_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "fit-regression-predictor",
            cx.begin.columns,
            pred_now.as_deref(),
            None,
        ) {
            let prev = pred_now.unwrap_or_default();
            if draft
                .value("target_column")
                .is_some_and(|t| t.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("target_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("predictor_column", col);
            changed = true;
        }

        if output_of(draft) == "predict" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "PREDICTED COLUMN");
            if let Some(text) = text_field(
                ui,
                draft,
                "predicted_column",
                PREDICTED_COLUMN_FIELD,
                "default predicted",
            ) {
                draft.set("predicted_column", text);
                changed = true;
            }

            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "RESIDUAL COLUMN (OPTIONAL)");
            if let Some(text) = text_field(
                ui,
                draft,
                "residual_column",
                RESIDUAL_COLUMN_FIELD,
                "optional, e.g. residual",
            ) {
                draft.set("residual_column", text);
                changed = true;
            }
        }

        let target = draft.value("target_column").unwrap_or_default().to_string();
        let predictor = draft
            .value("predictor_column")
            .unwrap_or_default()
            .to_string();
        let available: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&target) && !c.eq_ignore_ascii_case(&predictor))
            .cloned()
            .collect();
        if !available.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "FIT PER GROUP (OPTIONAL)");
            let selected = parse_column_list(draft.value("group_by").unwrap_or_default());
            if let Some(col) =
                column_checklist(ui, cx, "fit-regression-group-by", &available, &selected)
            {
                let before = draft.value("group_by").unwrap_or_default().to_string();
                draft.set(
                    "group_by",
                    toggle_in_table_order(&before, &col, cx.begin.columns),
                );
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
    long_name: "fit-regression",
    verb: "fit-regression",
    stage: Stage::Model,
    icon: "chart-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "regression",
        from: By::Name("target_column"),
        with_by: false,
    },
};

/// `fit-regression`'s slot.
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
            long_name: "fit-regression".to_string(),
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
    fn switching_to_summary_clears_predict_columns() {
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
        assert_eq!(draft.value("target_column"), Some("rooms"));
        assert_eq!(draft.value("predictor_column"), Some("house_age"));

        set_output(&mut draft, "predict");
        draft.set("predicted_column", "y_hat".to_string());
        draft.set("residual_column", "resid".to_string());
        assert_eq!(draft.value("output"), Some("predict"));

        set_output(&mut draft, "summary");
        assert_eq!(draft.value("output"), Some(""));
        assert_eq!(draft.value("predicted_column"), Some(""));
        assert_eq!(draft.value("residual_column"), Some(""));
    }
}
