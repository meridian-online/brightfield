//! `rollup-rows` in the window: summarise rows with subtotals and grand totals
//! using `ROLLUP`, `CUBE`, or `GROUPING SETS`, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from `shift-g` on a cell, from "Add subtotals" on a column
//! header's menu, or from the palette. It opens rolling up the cursor's column
//! with `count(*) AS n`, so the preview renders at once and Enter keeps the
//! step (`<table>_rolled_up_by_<column>`).

use brightfield_workbench::chrome;
use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, is_numeric_column, list_contains,
    parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's `aggregates` text field.
pub const AGGREGATES_FIELD: &str = "rollup-rows-aggregates";

/// The id of the form's `sets` text field (shown when `mode` is `grouping_sets`).
pub const SETS_FIELD: &str = "rollup-rows-sets";

/// The id of the form's `grouping_column` text field.
pub const GROUPING_COLUMN_FIELD: &str = "rollup-rows-grouping-column";

const MODES: [(&str, &str); 3] = [
    ("rollup", "rollup"),
    ("cube", "cube"),
    ("grouping_sets", "grouping sets"),
];

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("rollup-rows")))?;
    let mut draft = Draft::empty("rollup-rows");
    draft.on = b.table.map(str::to_string);
    draft.set("group_by", format_column_list(&[column.to_string()]));
    let count = if column.eq_ignore_ascii_case("n") {
        "count(*) AS n_2"
    } else {
        "count(*) AS n"
    };
    draft.set("aggregates", count.to_string());
    Ok(draft)
}

/// Build a valid `GROUPING SETS` list from `group_by` when switching to
/// `grouping_sets` while `sets` is empty.
fn default_sets(group_by: &str, quote: &dyn Fn(&str) -> String) -> String {
    let cols = parse_column_list(group_by);
    if cols.is_empty() {
        return "()".to_string();
    }
    let quoted: Vec<String> = cols.iter().map(|c| quote(c)).collect();
    let mut parts: Vec<String> = (1..=quoted.len())
        .rev()
        .map(|len| format!("({})", quoted[..len].join(", ")))
        .collect();
    parts.push("()".to_string());
    parts.join(", ")
}

/// Switch `mode`: clear `sets` when leaving `grouping_sets` (since `arc`
/// refuses `sets` on `rollup` and `cube`), and prefill `sets` when entering
/// `grouping_sets` with an empty field
/// (`switching_mode_seeds_and_clears_grouping_sets`).
fn set_mode(draft: &mut Draft, mode: &str, quote: &dyn Fn(&str) -> String) {
    draft.set("mode", mode.to_string());
    if mode == "grouping_sets" {
        if draft.value("sets").is_none_or(|s| s.trim().is_empty()) {
            let group_by = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("sets", default_sets(&group_by, quote));
        }
    } else {
        draft.set("sets", String::new());
    }
}

/// Append a quick aggregate item to `aggregates` if not already present.
fn append_aggregate(draft: &mut Draft, item: &str) {
    let current = draft.value("aggregates").unwrap_or_default().trim();
    if current.is_empty() {
        draft.set("aggregates", item.to_string());
    } else if !current.contains(item) {
        draft.set("aggregates", format!("{current}, {item}"));
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "rollup-rows-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("rollup")
            .to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen, cx.begin.quote);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "GROUP BY");
        let grouped = parse_column_list(draft.value("group_by").unwrap_or_default());
        if let Some(col) =
            column_checklist(ui, cx, "rollup-rows-group-by", cx.begin.columns, &grouped)
        {
            let before = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", toggle_in_pick_order(&before, &col));
            changed = true;
        }

        let mode_now = draft
            .value("mode")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("rollup");
        if mode_now == "grouping_sets" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "GROUPING SETS");
            if let Some(text) = text_field(ui, draft, "sets", SETS_FIELD, "(region), (product), ()")
            {
                draft.set("sets", text);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "AGGREGATES");
        if let Some(text) = text_field(
            ui,
            draft,
            "aggregates",
            AGGREGATES_FIELD,
            "sum(amount) AS total, count(*) AS n",
        ) {
            draft.set("aggregates", text);
            changed = true;
        }
        let grouped_now = parse_column_list(draft.value("group_by").unwrap_or_default());
        let numeric_offers: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| !list_contains(&grouped_now, c) && is_numeric_column(cx.begin, c))
            .take(3)
            .map(|c| {
                let q = (cx.begin.quote)(c);
                let alias = (cx.begin.quote)(&format!("sum_{c}"));
                format!("sum({q}) AS {alias}")
            })
            .collect();
        if !numeric_offers.is_empty() {
            ui.add_space(spacing::SPACE_2);
            ui.horizontal_wrapped(|ui| {
                for offer in &numeric_offers {
                    let label = format!("+ {offer}");
                    let words = egui::RichText::new(label).font(ui_font());
                    if chrome::selectable_row(ui, false, words).clicked() {
                        append_aggregate(draft, offer);
                        changed = true;
                    }
                }
            });
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SUBTOTAL INDICATOR");
        if let Some(text) = text_field(
            ui,
            draft,
            "grouping_column",
            GROUPING_COLUMN_FIELD,
            "optional, e.g. is_subtotal",
        ) {
            draft.set("grouping_column", text);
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
    long_name: "rollup-rows",
    verb: "rollup-rows",
    stage: Stage::Shape,
    icon: "hierarchy",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "rolled_up",
        from: By::Value("group_by"),
        with_by: true,
    },
};

/// `rollup-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_mode_seeds_and_clears_grouping_sets() {
        let mut draft = Draft::empty("rollup-rows");
        draft.set("group_by", "region, product".to_string());
        let quote = |s: &str| s.to_string();

        set_mode(&mut draft, "grouping_sets", &quote);
        assert_eq!(draft.value("mode"), Some("grouping_sets"));
        assert_eq!(draft.value("sets"), Some("(region, product), (region), ()"));

        set_mode(&mut draft, "cube", &quote);
        assert_eq!(draft.value("mode"), Some("cube"));
        assert_eq!(draft.value("sets"), Some(""));
    }
}
