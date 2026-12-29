//! `test-means` in the window: two-sample (Welch's or Student's), paired, or
//! one-sample t-test with confidence interval and Cohen's d, asked in a form in
//! the inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu. It opens on `two_sample` when a second column exists (picking
//! a two-group column first) or `one_sample` on a single-column table, clears
//! mode-forbidden parameters on every switch across `two_sample`, `paired`, and
//! `one_sample`, and keeps on Enter (`<table>_ttest_<value_column>`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, is_numeric_column, on_or_unset,
    scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const KINDS: [(&str, &str); 3] = [
    ("two_sample", "two sample"),
    ("paired", "paired"),
    ("one_sample", "one sample"),
];

const ALTERNATIVES: [(&str, &str); 3] = [
    ("two_sided", "two-sided"),
    ("less", "less"),
    ("greater", "greater"),
];

/// The id of the form's `mean` reference-value field.
pub const MEAN_FIELD: &str = "test-means-mean";

/// The id of the form's `confidence` text field.
pub const CONFIDENCE_FIELD: &str = "test-means-confidence";

fn pick_group_column(b: &Begin<'_>, value_col: &str) -> Option<String> {
    // Prefer a column with exactly two distinct values, then any non-numeric
    // column, then any column other than `value_col`.
    b.facts
        .iter()
        .find(|f| !f.column.eq_ignore_ascii_case(value_col) && f.distinct == 2)
        .map(|f| f.column.clone())
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| {
                    !c.eq_ignore_ascii_case(value_col)
                        && !b.facts.is_empty()
                        && !is_numeric_column(b, c)
                })
                .cloned()
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(value_col))
                .cloned()
        })
}

fn pick_other_column(b: &Begin<'_>, value_col: &str) -> Option<String> {
    b.columns
        .iter()
        .find(|c| !c.eq_ignore_ascii_case(value_col) && is_numeric_column(b, c))
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(value_col))
        })
        .cloned()
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("test-means")))?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("test-means")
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

    let mut draft = Draft::empty("test-means");
    draft.on = Some(table.to_string());
    draft.set("value_column", value_col.clone());
    if let Some(group) = pick_group_column(b, &value_col) {
        draft.set("group_column", group);
    } else {
        draft.set("kind", "one_sample".to_string());
    }
    Ok(draft)
}

fn kind_of(draft: &Draft) -> &str {
    draft
        .value("kind")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("two_sample")
}

fn alternative_of(draft: &Draft) -> &str {
    draft
        .value("alternative")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("two_sided")
}

/// Switch `kind`, clearing every parameter arc forbids for the chosen kind and
/// seeding `group_column` or `other_column` when switching into a two-column
/// kind (`kind_switches_clear_forbidden_arguments`).
fn set_kind(draft: &mut Draft, kind: &str, begin: &Begin<'_>) {
    if kind == "two_sample" {
        draft.set("kind", String::new());
    } else {
        draft.set("kind", kind.to_string());
    }
    let val = draft.value("value_column").unwrap_or_default().to_string();
    match kind {
        "two_sample" => {
            draft.set("other_column", String::new());
            draft.set("mean", String::new());
            if draft
                .value("group_column")
                .is_none_or(|v| v.trim().is_empty())
            {
                if let Some(group) = pick_group_column(begin, &val) {
                    draft.set("group_column", group);
                }
            }
        }
        "paired" => {
            draft.set("group_column", String::new());
            draft.set("mean", String::new());
            draft.set("equal_variances", String::new());
            if draft
                .value("other_column")
                .is_none_or(|v| v.trim().is_empty())
            {
                if let Some(other) = pick_other_column(begin, &val) {
                    draft.set("other_column", other);
                }
            }
        }
        _ => {
            draft.set("group_column", String::new());
            draft.set("other_column", String::new());
            draft.set("equal_variances", String::new());
        }
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "test-means-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEST");
        let kind = kind_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &KINDS, &kind) {
            set_kind(draft, chosen, cx.begin);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VALUE COLUMN");
        let val_now = draft.value("value_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "test-means-value",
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
                draft.set("group_column", prev.clone());
            }
            if draft
                .value("other_column")
                .is_some_and(|o| o.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("other_column", prev);
            }
            draft.set("value_column", col);
            changed = true;
        }

        let current_kind = kind_of(draft).to_string();
        match current_kind.as_str() {
            "two_sample" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "GROUP COLUMN");
                let group_now = draft.value("group_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "test-means-group",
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

                ui.add_space(spacing::SPACE_4);
                let eq_var = draft
                    .value("equal_variances")
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
                if let Some(next) =
                    bool_toggle(ui, cx, "Assume equal variances (Student's t-test)", eq_var)
                {
                    draft.set("equal_variances", on_or_unset(next));
                    changed = true;
                }
            }
            "paired" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OTHER COLUMN");
                let other_now = draft.value("other_column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "test-means-other",
                    cx.begin.columns,
                    other_now.as_deref(),
                    None,
                ) {
                    let prev = other_now.unwrap_or_default();
                    if draft
                        .value("value_column")
                        .is_some_and(|v| v.eq_ignore_ascii_case(&col))
                        && !prev.is_empty()
                    {
                        draft.set("value_column", prev);
                    }
                    draft.set("other_column", col);
                    changed = true;
                }
            }
            _ => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "REFERENCE MEAN");
                if let Some(text) = text_field(ui, draft, "mean", MEAN_FIELD, "0") {
                    draft.set("mean", text);
                    changed = true;
                }
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ALTERNATIVE");
        let alt = alternative_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &ALTERNATIVES, &alt) {
            if chosen == "two_sided" {
                draft.set("alternative", String::new());
            } else {
                draft.set("alternative", chosen.to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CONFIDENCE LEVEL");
        if let Some(text) = text_field(ui, draft, "confidence", CONFIDENCE_FIELD, "0.95") {
            draft.set("confidence", text);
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
    long_name: "test-means",
    verb: "test-means",
    stage: Stage::Model,
    icon: "chart-histogram",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "ttest",
        from: By::Name("value_column"),
        with_by: false,
    },
};

/// `test-means`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::{empty_description, test_fact};
    use super::*;

    #[test]
    fn kind_switches_clear_forbidden_arguments() {
        let cols: Vec<String> = ["group", "before", "after"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let mut group_fact = test_fact("group", "VARCHAR");
        group_fact.distinct = 2;
        let facts = vec![
            group_fact,
            test_fact("before", "DOUBLE"),
            test_fact("after", "DOUBLE"),
        ];
        let d = empty_description("test-means");
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("trial"),
            column: Some("before"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        assert_eq!(draft.value("value_column"), Some("before"));
        assert_eq!(draft.value("group_column"), Some("group"));
        assert_eq!(draft.value("kind"), None);

        draft.set("equal_variances", "true".to_string());
        set_kind(&mut draft, "paired", &b);
        assert_eq!(draft.value("kind"), Some("paired"));
        assert_eq!(draft.value("other_column"), Some("after"));
        assert_eq!(draft.value("group_column"), Some(""));
        assert_eq!(draft.value("equal_variances"), Some(""));

        set_kind(&mut draft, "one_sample", &b);
        assert_eq!(draft.value("kind"), Some("one_sample"));
        assert_eq!(draft.value("other_column"), Some(""));
        draft.set("mean", "10".to_string());

        set_kind(&mut draft, "two_sample", &b);
        assert_eq!(draft.value("kind"), Some(""));
        assert_eq!(draft.value("group_column"), Some("group"));
        assert_eq!(draft.value("mean"), Some(""));
    }
}
