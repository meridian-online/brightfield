//! `normalise-table` in the window: gather each group's values from one column
//! into numbered positional columns, asked in a form in the inspector's
//! Operation section.
//!
//! It starts from `shift-n` on a cell, from "Gather rows into columns" on a
//! column header's menu, or from the palette. It opens grouping by the
//! cursor's column, gathering the first other column (or the same column on a
//! single-column table) into 3 numbered columns, so the preview renders at
//! once and Enter keeps the step (`<table>_normalised_by_<column>`).

use meridian_design::spacing;

use super::form::{
    caption, column_checklist, column_single_select, format_column_list, parse_column_list,
    scroll_form, stepped_int_field, text_field, toggle_in_pick_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Default number of numbered columns to extract.
const DEFAULT_COUNT: &str = "3";

/// The id of the form's `count` field.
pub const COUNT_FIELD: &str = "normalise-table-count";

/// The id of the form's `order_by` text field.
pub const ORDER_BY_FIELD: &str = "normalise-table-order-by";

/// The id of the form's `prefix` text field.
pub const PREFIX_FIELD: &str = "normalise-table-prefix";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("normalise-table")))?;
    let value = b
        .columns
        .iter()
        .find(|c| !c.eq_ignore_ascii_case(column))
        .map_or(column, String::as_str);
    let mut draft = Draft::empty("normalise-table");
    draft.on = b.table.map(str::to_string);
    draft.set("group_by", format_column_list(&[column.to_string()]));
    draft.set("value", value.to_string());
    draft.set("count", DEFAULT_COUNT.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "normalise-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "GROUP BY");
        let grouped = parse_column_list(draft.value("group_by").unwrap_or_default());
        if let Some(col) = column_checklist(
            ui,
            cx,
            "normalise-table-group-by",
            cx.begin.columns,
            &grouped,
        ) {
            let before = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", toggle_in_pick_order(&before, &col));
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VALUE COLUMN");
        let value_now = draft.value("value").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "normalise-table-value",
            cx.begin.columns,
            value_now.as_deref(),
            None,
        ) {
            draft.set("value", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS TO EXTRACT");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "count",
                id: COUNT_FIELD,
                prefix: "Extract",
                suffix: "columns",
                hint: "3",
                bounds: (1, 1000),
            },
        ) {
            draft.set("count", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ORDER WITHIN GROUP");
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

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "COLUMN PREFIX");
        let hint = format!("{}_", draft.value("value").unwrap_or("value"));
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
    long_name: "normalise-table",
    verb: "normalise-table",
    stage: Stage::Shape,
    icon: "grid-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "normalised",
        from: By::Value("group_by"),
        with_by: true,
    },
};

/// `normalise-table`'s slot.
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
            long_name: "normalise-table".to_string(),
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
    fn begin_picks_another_column_for_value_when_available() {
        let cols: Vec<String> = ["city", "house_age"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("group_by"), Some("city"));
        assert_eq!(draft.value("value"), Some("house_age"));
        assert_eq!(draft.value("count"), Some("3"));
    }
}
