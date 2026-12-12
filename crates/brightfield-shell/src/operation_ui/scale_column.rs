//! `scale-column` in the window: rescale a numeric column by z-score, min-max
//! range, robust IQR, or logarithm, across the table or within groups, asked
//! in a form in the inspector's Operation section.
//!
//! It starts from `shift-z` on a cell, from "Rescale a number column" on a
//! column header's menu, or from the palette. It opens in `zscore` mode on the
//! cursor's column, so the preview renders at once on a numeric column and
//! Enter keeps the step (`<table>_scaled_<column>`).

use meridian_design::spacing;

use super::form::{caption, choice_row, column_single_select, note, scroll_form, text_field};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 6] = [
    ("zscore", "z-score"),
    ("minmax", "min-max"),
    ("robust", "robust IQR"),
    ("log", "ln"),
    ("log1p", "ln(x+1)"),
    ("log10", "log10"),
];

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "scale-column-into";

/// The id of the form's `partition_by` text field.
pub const PARTITION_BY_FIELD: &str = "scale-column-partition-by";

/// The id of the form's `min` text field.
pub const MIN_FIELD: &str = "scale-column-min";

/// The id of the form's `max` text field.
pub const MAX_FIELD: &str = "scale-column-max";

fn is_log_method(method: &str) -> bool {
    matches!(method, "log" | "log1p" | "log10")
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("scale-column")))?;
    let mut draft = Draft::empty("scale-column");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    Ok(draft)
}

/// Switch `method`, clearing `min`/`max` outside `minmax` and `partition_by`
/// in logarithm modes (`method_switches_clear_bounds_and_partition_when_forbidden`).
fn set_method(draft: &mut Draft, method: &str) {
    if method == "zscore" {
        draft.set("method", String::new());
    } else {
        draft.set("method", method.to_string());
    }
    if method != "minmax" {
        draft.set("min", String::new());
        draft.set("max", String::new());
    }
    if is_log_method(method) {
        draft.set("partition_by", String::new());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "scale-column-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "scale-column-source",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("zscore")
            .to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            set_method(draft, chosen);
            changed = true;
        }

        let method_now = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("zscore")
            .to_string();

        if method_now == "minmax" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TARGET RANGE");
            if let Some(text) = text_field(ui, draft, "min", MIN_FIELD, "min (default 0)") {
                draft.set("min", text);
                changed = true;
            }
            ui.add_space(spacing::SPACE_1);
            if let Some(text) = text_field(ui, draft, "max", MAX_FIELD, "max (default 1)") {
                draft.set("max", text);
                changed = true;
            }
        }

        if !is_log_method(&method_now) {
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
        } else {
            ui.add_space(spacing::SPACE_2);
            note(
                ui,
                cx,
                "Out-of-domain values become NULL instead of failing the run.",
            );
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT COLUMN");
        if let Some(text) = text_field(ui, draft, "into", INTO_FIELD, "blank replaces in place") {
            draft.set("into", text);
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
    long_name: "scale-column",
    verb: "scale-column",
    stage: Stage::Shape,
    icon: "adjustments",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "scaled",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `scale-column`'s slot.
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
            long_name: "scale-column".to_string(),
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
    fn method_switches_clear_bounds_and_partition_when_forbidden() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("column"), Some("house_age"));

        set_method(&mut draft, "minmax");
        draft.set("min", "-1".to_string());
        draft.set("max", "1".to_string());
        draft.set("partition_by", "city".to_string());

        set_method(&mut draft, "log1p");
        assert_eq!(draft.value("method"), Some("log1p"));
        assert_eq!(draft.value("min"), Some(""));
        assert_eq!(draft.value("max"), Some(""));
        assert_eq!(draft.value("partition_by"), Some(""));
    }
}
