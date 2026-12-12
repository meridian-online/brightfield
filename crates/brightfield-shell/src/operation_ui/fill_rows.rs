//! `fill-rows` in the window: forward-fill, backward-fill, or blank out
//! consecutive repeated values across rows, asked in the inspector's Operation
//! section.

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, note, parse_column_list,
    scroll_form, text_field, toggle_in_table_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// Fill directions offered by arc's `fill-rows`, in arc's order.
const DIRECTIONS: [(&str, &str); 3] = [
    ("down", "fill down"),
    ("up", "fill up"),
    ("blank_down", "blank repeated"),
];

fn direction_of(draft: &Draft) -> &str {
    draft
        .value("direction")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("down")
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("fill-rows")))?;
    let initial = b
        .column
        .or_else(|| {
            b.facts
                .iter()
                .find(|f| f.nulls > 0)
                .map(|f| f.column.as_str())
        })
        .or_else(|| b.columns.first().map(String::as_str))
        .ok_or_else(|| format!("{} needs a column.", super::title("fill-rows")))?;
    let mut draft = Draft::empty("fill-rows");
    draft.on = Some(table.to_string());
    draft.set("columns", format_column_list(&[initial.to_string()]));
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;

    scroll_form(ui, "fill-rows-form", |ui| {
        let direction = direction_of(draft).to_string();

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "DIRECTION");
        if let Some(chosen) = choice_row(ui, &DIRECTIONS, &direction) {
            let value = if chosen == "down" {
                String::new()
            } else {
                chosen.to_string()
            };
            draft.set("direction", value);
            changed = true;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "COLUMNS TO FILL");
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(clicked) =
            column_checklist(ui, cx, "fill-rows-columns", cx.begin.columns, &selected)
        {
            let next = toggle_in_table_order(
                draft.value("columns").unwrap_or_default(),
                &clicked,
                cx.begin.columns,
            );
            draft.set("columns", next);
            changed = true;
        }
        if selected.is_empty() {
            ui.add_space(spacing::SPACE_1);
            note(ui, cx, "Choose at least one column.");
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "ORDERED BY (OPTIONAL)");
        if let Some(text) = text_field(ui, draft, "order_by", "fill-rows-order-by", "date, id") {
            draft.set("order_by", text);
            changed = true;
        }

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "WITHIN EACH GROUP (PARTITION BY, OPTIONAL)");
        if let Some(text) = text_field(
            ui,
            draft,
            "partition_by",
            "fill-rows-partition-by",
            "region, product",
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
    long_name: "fill-rows",
    verb: "fill-rows",
    stage: Stage::Shape,
    icon: "arrow-down",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "filled_rows",
        from: By::Value("columns"),
        with_by: false,
    },
};

/// `fill-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;
    use brightfield_protocol::silver::FinetypeTransforms;

    fn empty_desc() -> OperationDescription {
        OperationDescription {
            long_name: "fill-rows".to_string(),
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
    fn begin_selects_cursor_column_and_encodes_comma_names() {
        let cols = vec!["price, usd".to_string(), "city".to_string()];
        let desc = empty_desc();
        let transforms = FinetypeTransforms::vendored();
        let quote = |name: &str| format!("\"{name}\"");
        let b = Begin {
            start: Start::Cell,
            table: Some("orders"),
            column: Some("price, usd"),
            columns: &cols,
            facts: &[],
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };
        let draft = begin(&b).expect("draft");
        assert_eq!(draft.value("columns"), Some("[\"price, usd\"]"));
        assert_eq!(direction_of(&draft), "down");
    }
}
