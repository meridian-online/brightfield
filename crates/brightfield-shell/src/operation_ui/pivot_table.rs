//! `pivot-table` in the window: reshape rows into wide columns using DuckDB
//! `PIVOT`, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-p` on a cell, from "Pivot a table" on a column
//! header's menu, or from the palette. It opens with `on` set to the cursor's
//! column and `values` set to `count(*)`, so the preview renders at once and
//! Enter keeps the step (`<table>_pivoted_by_<column>`).

use brightfield_workbench::chrome;
use meridian_design::spacing;

use super::form::{
    caption, column_checklist, format_column_list, is_numeric_column, note, parse_column_list,
    remove_from_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's `values` text field.
pub const VALUES_FIELD: &str = "pivot-table-values";

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("pivot-table")))?;
    let mut draft = Draft::empty("pivot-table");
    draft.on = b.table.map(str::to_string);
    draft.set("on", format_column_list(&[column.to_string()]));
    draft.set("values", "count(*)".to_string());
    Ok(draft)
}

/// Toggle `column` in `on`, removing it from `group_by` when added so the two
/// roles stay disjoint as `arc` requires.
fn toggle_on(draft: &mut Draft, column: &str) {
    let before = draft.value("on").unwrap_or_default().to_string();
    let next = toggle_in_pick_order(&before, column);
    draft.set("on", next.clone());
    if parse_column_list(&next)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(column))
    {
        let grouped = draft.value("group_by").unwrap_or_default().to_string();
        let trimmed = remove_from_list(&grouped, column);
        if trimmed != grouped {
            draft.set("group_by", trimmed);
        }
    }
}

/// Toggle `column` in `group_by`, removing it from `on` when added so the two
/// roles stay disjoint as `arc` requires.
fn toggle_group_by(draft: &mut Draft, column: &str) {
    let before = draft.value("group_by").unwrap_or_default().to_string();
    let next = toggle_in_pick_order(&before, column);
    draft.set("group_by", next.clone());
    if parse_column_list(&next)
        .iter()
        .any(|c| c.eq_ignore_ascii_case(column))
    {
        let on = draft.value("on").unwrap_or_default().to_string();
        let trimmed = remove_from_list(&on, column);
        if trimmed != on {
            draft.set("on", trimmed);
        }
    }
}

/// Quick aggregate expressions offered beneath the `values` field: `count(*)`,
/// plus `sum` and `avg` on the first numeric column not currently in `on`.
fn value_presets(b: &Begin<'_>, on: &[String]) -> Vec<String> {
    let mut presets = vec!["count(*)".to_string()];
    if let Some(col) = b
        .columns
        .iter()
        .find(|c| !on.iter().any(|o| o.eq_ignore_ascii_case(c)) && is_numeric_column(b, c))
    {
        let q = (b.quote)(col);
        presets.push(format!("sum({q})"));
        presets.push(format!("avg({q})"));
    }
    presets
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "pivot-table-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PIVOT COLUMNS");
        let on = parse_column_list(draft.value("on").unwrap_or_default());
        if let Some(col) = column_checklist(ui, cx, "pivot-table-on", cx.begin.columns, &on) {
            toggle_on(draft, &col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VALUES");
        if let Some(text) = text_field(ui, draft, "values", VALUES_FIELD, "count(*), sum(amount)") {
            draft.set("values", text);
            changed = true;
        }
        let current_values = draft.value("values").unwrap_or_default().trim().to_string();
        let on_now = parse_column_list(draft.value("on").unwrap_or_default());
        let presets = value_presets(cx.begin, &on_now);
        ui.add_space(spacing::SPACE_2);
        ui.horizontal_wrapped(|ui| {
            for preset in &presets {
                let words = egui::RichText::new(preset).font(ui_font());
                let active = current_values == *preset;
                if chrome::selectable_row(ui, active, words).clicked() && !active {
                    draft.set("values", preset.clone());
                    changed = true;
                }
            }
        });

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "GROUP BY");
        note(ui, cx, "Leave empty to group by all other columns.");
        let grouped = parse_column_list(draft.value("group_by").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "pivot-table-group-by", cx.begin.columns, &grouped)
        {
            toggle_group_by(draft, &col);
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
    long_name: "pivot-table",
    verb: "pivot-table",
    stage: Stage::Shape,
    icon: "table",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "pivoted",
        from: By::Value("on"),
        with_by: true,
    },
};

/// `pivot-table`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_on_and_group_by_keeps_roles_disjoint() {
        let mut draft = Draft::empty("pivot-table");
        draft.set("on", "region".to_string());
        draft.set("group_by", "product".to_string());

        toggle_on(&mut draft, "product");
        assert_eq!(draft.value("on"), Some("region, product"));
        assert_eq!(draft.value("group_by"), Some(""));

        toggle_group_by(&mut draft, "region");
        assert_eq!(draft.value("on"), Some("product"));
        assert_eq!(draft.value("group_by"), Some("region"));
    }
}
