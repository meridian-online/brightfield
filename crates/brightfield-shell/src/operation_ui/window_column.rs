//! `window-column` in the window: add a column computed across a SQL `OVER`
//! window, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-o` on a cell, from "Calculate across rows" on a
//! column header's menu, or from the palette. On a numeric column it opens
//! with a running total (`sum(<col>)` ordered by `<col>`); on any other column
//! it opens with `row_number()` ordered by `<col>`, so the preview renders at
//! once and Enter keeps the step (`<table>_window_<column>`).

use brightfield_workbench::chrome;
use meridian_design::spacing;

use super::form::{
    caption, choice_row, free_column_name, is_numeric_column, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's new `column` name field.
pub const COLUMN_FIELD: &str = "window-column-name";

/// The id of the form's `expression` text field.
pub const EXPRESSION_FIELD: &str = "window-column-expression";

/// The id of the form's `partition_by` text field.
pub const PARTITION_BY_FIELD: &str = "window-column-partition-by";

/// The id of the form's `order_by` text field.
pub const ORDER_BY_FIELD: &str = "window-column-order-by";

/// The id of the form's `frame` text field.
pub const FRAME_FIELD: &str = "window-column-frame";

const FRAME_CHOICES: [(&str, &str); 3] = [
    ("", "default"),
    (
        "ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW",
        "running",
    ),
    ("ROWS BETWEEN 2 PRECEDING AND CURRENT ROW", "3-row moving"),
];

/// Quick window presets `(label, expression, suggested_column_base)`.
fn presets(b: &Begin<'_>) -> Vec<(&'static str, String, String)> {
    let col = b
        .column
        .or_else(|| b.columns.first().map(String::as_str))
        .unwrap_or("value");
    let q = (b.quote)(col);
    let mut out = Vec::new();
    if is_numeric_column(b, col) {
        out.push(("sum", format!("sum({q})"), format!("running_{col}")));
        out.push(("avg", format!("avg({q})"), format!("avg_{col}")));
    }
    out.push((
        "row_number",
        "row_number()".to_string(),
        "row_num".to_string(),
    ));
    out.push(("rank", "rank()".to_string(), "row_rank".to_string()));
    out.push(("lag", format!("lag({q})"), format!("prev_{col}")));
    out.push(("lead", format!("lead({q})"), format!("next_{col}")));
    out
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("window-column")))?;
    let mut draft = Draft::empty("window-column");
    draft.on = b.table.map(str::to_string);
    let q = (b.quote)(column);
    let (expr, name_base) = if is_numeric_column(b, column) {
        (format!("sum({q})"), format!("running_{column}"))
    } else {
        ("row_number()".to_string(), "row_num".to_string())
    };
    draft.set("column", free_column_name(&name_base, b.columns));
    draft.set("expression", expr);
    draft.set("order_by", q);
    Ok(draft)
}

/// Apply a preset expression, updating the output column name if it is still
/// empty or matches one of the preset defaults.
fn apply_preset(draft: &mut Draft, b: &Begin<'_>, expr: String, name_base: &str) {
    let default_names: Vec<String> = presets(b)
        .into_iter()
        .map(|(_, _, base)| free_column_name(&base, b.columns))
        .collect();
    let current_name = draft.value("column").unwrap_or_default().trim();
    if current_name.is_empty()
        || default_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(current_name))
    {
        draft.set("column", free_column_name(name_base, b.columns));
    }
    draft.set("expression", expr);
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "window-column-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NEW COLUMN");
        if let Some(text) = text_field(ui, draft, "column", COLUMN_FIELD, "running_total") {
            draft.set("column", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "WINDOW EXPRESSION");
        if let Some(text) = text_field(
            ui,
            draft,
            "expression",
            EXPRESSION_FIELD,
            "sum(amount), lag(amount), row_number()",
        ) {
            draft.set("expression", text);
            changed = true;
        }
        let current_expr = draft
            .value("expression")
            .unwrap_or_default()
            .trim()
            .to_string();
        let offers = presets(cx.begin);
        ui.add_space(spacing::SPACE_2);
        ui.horizontal_wrapped(|ui| {
            for (label, expr, base) in &offers {
                let words = egui::RichText::new(*label).font(ui_font());
                let active = current_expr == *expr;
                if chrome::selectable_row(ui, active, words).clicked() && !active {
                    apply_preset(draft, cx.begin, expr.clone(), base);
                    changed = true;
                }
            }
        });

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PARTITION BY");
        if let Some(text) = text_field(
            ui,
            draft,
            "partition_by",
            PARTITION_BY_FIELD,
            "optional, e.g. region",
        ) {
            draft.set("partition_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "ORDER BY");
        if let Some(text) = text_field(
            ui,
            draft,
            "order_by",
            ORDER_BY_FIELD,
            "optional, e.g. order_date asc",
        ) {
            draft.set("order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FRAME");
        let frame_now = draft.value("frame").unwrap_or_default().trim();
        if let Some(chosen) = choice_row(ui, &FRAME_CHOICES, frame_now) {
            draft.set("frame", chosen.to_string());
            changed = true;
        }
        ui.add_space(spacing::SPACE_2);
        if let Some(text) = text_field(ui, draft, "frame", FRAME_FIELD, "optional SQL frame clause")
        {
            draft.set("frame", text);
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
    long_name: "window-column",
    verb: "window-column",
    stage: Stage::Shape,
    icon: "math-function",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "window",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `window-column`'s slot.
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
            long_name: "window-column".to_string(),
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
    fn begin_picks_sum_for_numeric_and_row_number_for_text() {
        let cols: Vec<String> = ["city", "amount"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![test_fact("city", "VARCHAR"), test_fact("amount", "DOUBLE")];
        let d = desc();
        let q = |s: &str| s.to_string();

        let num = begin(&Begin {
            start: Start::Cell,
            table: Some("sales"),
            column: Some("amount"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("numeric begins");
        assert_eq!(num.value("expression"), Some("sum(amount)"));
        assert_eq!(num.value("column"), Some("running_amount"));

        let text = begin(&Begin {
            start: Start::Cell,
            table: Some("sales"),
            column: Some("city"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("text begins");
        assert_eq!(text.value("expression"), Some("row_number()"));
        assert_eq!(text.value("column"), Some("row_num"));
    }
}
