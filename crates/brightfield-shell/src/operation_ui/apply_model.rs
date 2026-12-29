//! `apply-model` in the window: score each row of a table with a model table
//! trained by `train-linear-model` or `sklearn_linear`, picked in the spine,
//! asked in a form in the inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu, opening the spine pick first for the required `model` role.
//! Once a model table is taken, `begin` keeps arc's `prediction` default (or a
//! non-clashing name when the table already holds `prediction`), offers an
//! optional `probability_column`, and keeps on Enter (`<table>_scored_<model>`).

use meridian_design::spacing;

use super::form::{caption, free_column_name, list_contains, note, scroll_form, text_field};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `prediction_column` text field.
pub const PREDICTION_COLUMN_FIELD: &str = "apply-model-prediction-column";

/// The id of the form's `probability_column` text field.
pub const PROBABILITY_COLUMN_FIELD: &str = "apply-model-probability-column";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("apply-model")))?;
    let (model, _) = b.taken.first().ok_or_else(|| {
        format!(
            "{} needs a model table, picked in the sidebar.",
            super::title("apply-model")
        )
    })?;
    let mut draft = Draft::empty("apply-model");
    draft.on = Some(table.to_string());
    draft.reads = vec![("model".to_string(), model.clone())];
    if list_contains(b.columns, "prediction") {
        draft.set(
            "prediction_column",
            free_column_name("prediction", b.columns),
        );
    }
    Ok(draft)
}

fn model_of(draft: &Draft) -> &str {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "model")
        .map_or("", |(_, table)| table.as_str())
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "apply-model-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODEL TABLE");
        note(ui, cx, model_of(draft));

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PREDICTION COLUMN");
        if let Some(text) = text_field(
            ui,
            draft,
            "prediction_column",
            PREDICTION_COLUMN_FIELD,
            "default prediction",
        ) {
            draft.set("prediction_column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PROBABILITY COLUMN (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "probability_column",
            PROBABILITY_COLUMN_FIELD,
            "optional, e.g. probability",
        ) {
            draft.set("probability_column", text);
            changed = true;
        }
        note(
            ui,
            cx,
            "Available for logistic regression, softmax regression, and naive Bayes models.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "apply-model",
    verb: "apply-model",
    stage: Stage::Model,
    icon: "transform",
    starts: &[
        Start::Spine { role: "model" },
        Start::Cell,
        Start::Header(HeaderPart::Menu),
    ],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "scored",
        from: By::Read("model"),
        with_by: false,
    },
};

/// `apply-model`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::empty_description;
    use super::*;

    #[test]
    fn begin_reads_taken_model_and_avoids_prediction_name_clash() {
        let cols: Vec<String> = ["x1", "x2"].iter().map(|c| (*c).to_string()).collect();
        let taken = vec![("iris_model".to_string(), vec!["algorithm".to_string()])];
        let d = empty_description("apply-model");
        let q = |s: &str| s.to_string();

        let clean = begin(&Begin {
            start: Start::Spine { role: "model" },
            table: Some("iris"),
            column: Some("x1"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(
            clean.reads,
            vec![("model".to_string(), "iris_model".to_string())]
        );
        assert_eq!(clean.value("prediction_column"), None);

        let cols_with_pred: Vec<String> = ["x1", "prediction"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let clashing = begin(&Begin {
            start: Start::Spine { role: "model" },
            table: Some("iris"),
            column: Some("x1"),
            columns: &cols_with_pred,
            facts: &[],
            description: &d,
            taken: &taken,
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with clash");
        assert_eq!(clashing.value("prediction_column"), Some("prediction_2"));
    }
}
