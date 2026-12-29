//! `test-counts` in the window: chi-square test of independence between two
//! category columns or goodness of fit across one category column, asked in a
//! form in the inspector's Operation section.
//!
//! It starts from the palette, the Model ribbon tab, the Data menu, or a column
//! header's menu. It opens on `independence` when two columns exist (picking
//! non-numeric category columns first) or `goodness_of_fit` on a single-column
//! table, clears `other_column` and `continuity_correction` when switching to
//! `goodness_of_fit`, and keeps on Enter (`<table>_chisq_<category_column>`).

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, is_numeric_column, on_or_unset,
    scroll_form,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const KINDS: [(&str, &str); 2] = [
    ("independence", "independence"),
    ("goodness_of_fit", "goodness of fit"),
];

fn pick_other_category(b: &Begin<'_>, category_col: &str) -> Option<String> {
    b.columns
        .iter()
        .find(|c| {
            !c.eq_ignore_ascii_case(category_col) && !b.facts.is_empty() && !is_numeric_column(b, c)
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(category_col))
        })
        .cloned()
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("test-counts")))?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("test-counts")
        ));
    }
    let category = if let Some(cur) = b.column {
        if b.facts.is_empty() || !is_numeric_column(b, cur) {
            cur.to_string()
        } else {
            b.columns
                .iter()
                .find(|c| !is_numeric_column(b, c))
                .cloned()
                .unwrap_or_else(|| cur.to_string())
        }
    } else {
        b.columns
            .iter()
            .find(|c| !b.facts.is_empty() && !is_numeric_column(b, c))
            .cloned()
            .unwrap_or_else(|| b.columns[0].clone())
    };

    let mut draft = Draft::empty("test-counts");
    draft.on = Some(table.to_string());
    draft.set("category_column", category.clone());
    if let Some(other) = pick_other_category(b, &category) {
        draft.set("other_column", other);
    } else {
        draft.set("kind", "goodness_of_fit".to_string());
    }
    Ok(draft)
}

fn kind_of(draft: &Draft) -> &str {
    draft
        .value("kind")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("independence")
}

/// Switch `kind`, clearing `other_column` and `continuity_correction` on
/// `goodness_of_fit` where arc forbids them
/// (`switching_to_goodness_of_fit_clears_independence_arguments`).
fn set_kind(draft: &mut Draft, kind: &str, begin: &Begin<'_>) {
    if kind == "independence" {
        draft.set("kind", String::new());
        if draft
            .value("other_column")
            .is_none_or(|v| v.trim().is_empty())
        {
            let cat = draft.value("category_column").unwrap_or_default();
            if let Some(other) = pick_other_category(begin, cat) {
                draft.set("other_column", other);
            }
        }
    } else {
        draft.set("kind", kind.to_string());
        draft.set("other_column", String::new());
        draft.set("continuity_correction", String::new());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "test-counts-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEST");
        let kind = kind_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &KINDS, &kind) {
            set_kind(draft, chosen, cx.begin);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CATEGORY COLUMN");
        let cat_now = draft.value("category_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "test-counts-category",
            cx.begin.columns,
            cat_now.as_deref(),
            None,
        ) {
            let prev = cat_now.unwrap_or_default();
            if draft
                .value("other_column")
                .is_some_and(|o| o.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("other_column", prev);
            }
            draft.set("category_column", col);
            changed = true;
        }

        if kind_of(draft) == "independence" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "OTHER CATEGORY COLUMN");
            let other_now = draft.value("other_column").map(str::to_string);
            if let Some(Some(col)) = column_single_select(
                ui,
                cx,
                "test-counts-other",
                cx.begin.columns,
                other_now.as_deref(),
                None,
            ) {
                let prev = other_now.unwrap_or_default();
                if draft
                    .value("category_column")
                    .is_some_and(|c| c.eq_ignore_ascii_case(&col))
                    && !prev.is_empty()
                {
                    draft.set("category_column", prev);
                }
                draft.set("other_column", col);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            let yates = draft
                .value("continuity_correction")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            if let Some(next) = bool_toggle(
                ui,
                cx,
                "Apply Yates' continuity correction (2\u{00d7}2 only)",
                yates,
            ) {
                draft.set("continuity_correction", on_or_unset(next));
                changed = true;
            }
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "test-counts",
    verb: "test-counts",
    stage: Stage::Model,
    icon: "grid-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "chisq",
        from: By::Name("category_column"),
        with_by: false,
    },
};

/// `test-counts`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::super::form::{empty_description, test_fact};
    use super::*;

    #[test]
    fn switching_to_goodness_of_fit_clears_independence_arguments() {
        let cols: Vec<String> = ["amount", "plan", "churned"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("amount", "DOUBLE"),
            test_fact("plan", "VARCHAR"),
            test_fact("churned", "VARCHAR"),
        ];
        let d = empty_description("test-counts");
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("customers"),
            column: Some("amount"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        assert_eq!(draft.value("category_column"), Some("plan"));
        assert_eq!(draft.value("other_column"), Some("churned"));
        assert_eq!(draft.value("kind"), None);

        draft.set("continuity_correction", "true".to_string());
        set_kind(&mut draft, "goodness_of_fit", &b);
        assert_eq!(draft.value("kind"), Some("goodness_of_fit"));
        assert_eq!(draft.value("other_column"), Some(""));
        assert_eq!(draft.value("continuity_correction"), Some(""));

        set_kind(&mut draft, "independence", &b);
        assert_eq!(draft.value("kind"), Some(""));
        assert_eq!(draft.value("other_column"), Some("churned"));
    }
}
