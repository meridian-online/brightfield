//! `find-outliers` in the window: detect numeric outliers by interquartile
//! range (`iqr`), standard deviations from the mean (`zscore`), or median
//! absolute deviation (`modified_zscore`), and flag, keep, or drop them, asked
//! in a form in the inspector's Operation section.
//!
//! It starts from `a` on a cell, from "Find outliers" on a column header's
//! menu, from the Model ribbon tab, or from the palette. It opens on the
//! cursor's column when numeric (or the first numeric column when the cursor is
//! on text) in `iqr` / `flag` mode, so the preview runs live at once and Enter
//! keeps the step (`<table>_outliers_<column>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_single_select, is_numeric_column, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 3] = [
    ("iqr", "IQR fence"),
    ("zscore", "z-score"),
    ("modified_zscore", "modified (MAD)"),
];

const ACTIONS: [(&str, &str); 3] = [
    ("flag", "flag rows"),
    ("keep_outliers", "keep outliers"),
    ("drop_outliers", "drop outliers"),
];

/// The id of the form's `threshold` text field.
pub const THRESHOLD_FIELD: &str = "find-outliers-threshold";

/// The id of the form's `partition_by` text field.
pub const PARTITION_BY_FIELD: &str = "find-outliers-partition-by";

/// The id of the form's `flag_column` text field.
pub const FLAG_COLUMN_FIELD: &str = "find-outliers-flag-column";

/// The id of the form's `score_column` text field.
pub const SCORE_COLUMN_FIELD: &str = "find-outliers-score-column";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("find-outliers")))?;
    let chosen = if !b.facts.is_empty() && !is_numeric_column(b, column) {
        b.columns
            .iter()
            .find(|c| is_numeric_column(b, c))
            .map_or(column, String::as_str)
    } else {
        column
    };
    let mut draft = Draft::empty("find-outliers");
    draft.on = b.table.map(str::to_string);
    draft.set("column", chosen.to_string());
    Ok(draft)
}

fn method_of(draft: &Draft) -> &str {
    draft
        .value("method")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("iqr")
}

fn action_of(draft: &Draft) -> &str {
    draft
        .value("action")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("flag")
}

/// Switch `action`, clearing `flag_column` and `score_column` outside `flag`
/// mode, where arc refuses them (`action_switches_clear_flag_and_score_columns`).
fn set_action(draft: &mut Draft, action: &str) {
    if action == "flag" {
        draft.set("action", String::new());
    } else {
        draft.set("action", action.to_string());
        draft.set("flag_column", String::new());
        draft.set("score_column", String::new());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "find-outliers-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NUMERIC COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "find-outliers-column",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = method_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            if chosen == "iqr" {
                draft.set("method", String::new());
            } else {
                draft.set("method", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "THRESHOLD");
        let hint = match method_of(draft) {
            "zscore" => "default 3.0",
            "modified_zscore" => "default 3.5",
            _ => "default 1.5",
        };
        if let Some(text) = text_field(ui, draft, "threshold", THRESHOLD_FIELD, hint) {
            draft.set("threshold", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ACTION");
        let action = action_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &ACTIONS, &action) {
            set_action(draft, chosen);
            changed = true;
        }

        if action_of(draft) == "flag" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "FLAG COLUMN");
            if let Some(text) =
                text_field(ui, draft, "flag_column", FLAG_COLUMN_FIELD, "is_outlier")
            {
                draft.set("flag_column", text);
                changed = true;
            }

            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "SCORE COLUMN (OPTIONAL)");
            if let Some(text) = text_field(
                ui,
                draft,
                "score_column",
                SCORE_COLUMN_FIELD,
                "optional, e.g. outlier_score",
            ) {
                draft.set("score_column", text);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "WITHIN GROUPS (OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "partition_by",
            PARTITION_BY_FIELD,
            "optional, e.g. city",
        ) {
            draft.set("partition_by", text);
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
    long_name: "find-outliers",
    verb: "find-outliers",
    stage: Stage::Model,
    icon: "filter",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "outliers",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `find-outliers`' slot.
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
            long_name: "find-outliers".to_string(),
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
    fn action_switches_clear_flag_and_score_columns() {
        let cols: Vec<String> = ["city", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("column"), Some("house_age"));

        draft.set("flag_column", "flagged".to_string());
        draft.set("score_column", "z".to_string());
        set_action(&mut draft, "keep_outliers");
        assert_eq!(draft.value("action"), Some("keep_outliers"));
        assert_eq!(draft.value("flag_column"), Some(""));
        assert_eq!(draft.value("score_column"), Some(""));
    }
}
