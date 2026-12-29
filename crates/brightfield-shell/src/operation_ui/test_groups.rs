//! `test-groups` in the window: one-way analysis of variance (ANOVA) testing
//! whether the means of two or more groups differ, asked in a form in the
//! inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu. It proposes a numeric `value_column` and a disjoint
//! categorical `group_column` so the preview runs live at once, and keeps on
//! Enter (`<table>_anova_<value_column>`).

use meridian_design::spacing;

use super::form::{caption, column_single_select, is_numeric_column, scroll_form};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("test-groups")))?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("test-groups")
        ));
    }
    let numeric: Vec<&String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .collect();
    let value_col = if let Some(cur) = b.column {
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
    let group_col = b
        .columns
        .iter()
        .find(|c| {
            !c.eq_ignore_ascii_case(&value_col) && !b.facts.is_empty() && !is_numeric_column(b, c)
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(&value_col))
        })
        .cloned()
        .unwrap_or_else(|| b.columns[1].clone());

    let mut draft = Draft::empty("test-groups");
    draft.on = Some(table.to_string());
    draft.set("value_column", value_col);
    draft.set("group_column", group_col);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "test-groups-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VALUE COLUMN");
        let val_now = draft.value("value_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "test-groups-value",
            cx.begin.columns,
            val_now.as_deref(),
            None,
        ) {
            let prev = val_now.unwrap_or_default();
            if draft
                .value("group_column")
                .is_some_and(|g| g.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("group_column", prev);
            }
            draft.set("value_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "GROUP COLUMN");
        let group_now = draft.value("group_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "test-groups-group",
            cx.begin.columns,
            group_now.as_deref(),
            None,
        ) {
            let prev = group_now.unwrap_or_default();
            if draft
                .value("value_column")
                .is_some_and(|v| v.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("value_column", prev);
            }
            draft.set("group_column", col);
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
    long_name: "test-groups",
    verb: "test-groups",
    stage: Stage::Model,
    icon: "chart-bar",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "anova",
        from: By::Name("value_column"),
        with_by: false,
    },
};

/// `test-groups`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::{empty_description, test_fact};
    use super::*;

    #[test]
    fn begin_pairs_numeric_value_with_categorical_group() {
        let cols: Vec<String> = ["region", "sales", "units"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("region", "VARCHAR"),
            test_fact("sales", "DOUBLE"),
            test_fact("units", "INTEGER"),
        ];
        let d = empty_description("test-groups");
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("orders"),
            column: Some("region"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("value_column"), Some("sales"));
        assert_eq!(draft.value("group_column"), Some("region"));
    }
}
