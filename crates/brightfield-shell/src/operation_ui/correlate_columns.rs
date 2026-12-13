//! `correlate-columns` in the window: compute pairwise Pearson or Spearman
//! correlation, sample or population covariance, or a two-column contingency
//! table, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-k` on a cell, from "Measure correlation" on a column
//! header's menu, or from the palette. When the table holds at least two
//! numeric columns it opens on Pearson correlation over up to four numeric
//! columns (starting with the cursor's when numeric); on tables with fewer
//! than two numeric columns it opens on a two-column `crosstab`. Enter keeps
//! the step (`<table>_correlated`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, format_column_list, is_numeric_column, note,
    parse_column_list, scroll_form, toggle_in_pick_order,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const METHODS: [(&str, &str); 5] = [
    ("pearson", "pearson"),
    ("spearman", "spearman"),
    ("covariance_sample", "cov (sample)"),
    ("covariance_population", "cov (pop)"),
    ("crosstab", "crosstab"),
];

const SHAPES: [(&str, &str); 2] = [("pairs", "pairs"), ("matrix", "matrix")];

/// Maximum numeric columns preselected on open so wide tables preview fast.
const INITIAL_NUMERIC_CAP: usize = 4;

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("correlate-columns")
        )
    })?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("correlate-columns")
        ));
    }
    let mut draft = Draft::empty("correlate-columns");
    draft.on = Some(table.to_string());

    let numeric: Vec<String> = b
        .columns
        .iter()
        .filter(|c| is_numeric_column(b, c))
        .cloned()
        .collect();
    if numeric.len() >= 2 {
        let mut chosen = Vec::new();
        if let Some(cur) = b.column {
            if let Some(exact) = numeric.iter().find(|c| c.eq_ignore_ascii_case(cur)) {
                chosen.push(exact.clone());
            }
        }
        for col in numeric {
            if !chosen.iter().any(|c| c.eq_ignore_ascii_case(&col)) {
                chosen.push(col);
            }
            if chosen.len() >= INITIAL_NUMERIC_CAP {
                break;
            }
        }
        draft.set("columns", format_column_list(&chosen));
    } else {
        let mut chosen = Vec::new();
        if let Some(cur) = b.column {
            if let Some(exact) = b.columns.iter().find(|c| c.eq_ignore_ascii_case(cur)) {
                chosen.push(exact.clone());
            }
        }
        for col in b.columns {
            if !chosen.iter().any(|c| c.eq_ignore_ascii_case(col)) {
                chosen.push(col.clone());
            }
            if chosen.len() == 2 {
                break;
            }
        }
        draft.set("columns", format_column_list(&chosen));
        // Only fall back to crosstab when facts are present and confirm fewer
        // than two numeric columns; without facts, leave method on pearson.
        if !b.facts.is_empty() {
            draft.set("method", "crosstab".to_string());
        }
    }
    Ok(draft)
}

/// Switch `method`, trimming `columns` to its first two when switching to
/// `crosstab` with more than two selected so the preview stays live.
fn set_method(draft: &mut Draft, method: &str) {
    draft.set("method", method.to_string());
    if method == "crosstab" {
        let cols = parse_column_list(draft.value("columns").unwrap_or_default());
        if cols.len() > 2 {
            draft.set("columns", format_column_list(&cols[..2]));
        }
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "correlate-columns-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "METHOD");
        let method = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("pearson")
            .to_string();
        if let Some(chosen) = choice_row(ui, &METHODS, &method) {
            set_method(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LAYOUT");
        let shape = draft
            .value("shape")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("pairs")
            .to_string();
        if let Some(chosen) = choice_row(ui, &SHAPES, &shape) {
            draft.set("shape", chosen.to_string());
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS");
        let method_now = draft
            .value("method")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("pearson");
        if method_now == "crosstab" {
            note(ui, cx, "Pick exactly 2 columns for crosstab.");
        } else {
            note(ui, cx, "Pick at least 2 numeric columns.");
        }
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(col) = column_checklist(
            ui,
            cx,
            "correlate-columns-columns",
            cx.begin.columns,
            &selected,
        ) {
            let before = draft.value("columns").unwrap_or_default().to_string();
            draft.set("columns", toggle_in_pick_order(&before, &col));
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
    long_name: "correlate-columns",
    verb: "correlate-columns",
    stage: Stage::Shape,
    icon: "chart-dots",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "correlated",
        from: By::Nothing,
        with_by: false,
    },
};

/// `correlate-columns`'s slot.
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
            long_name: "correlate-columns".to_string(),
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
    fn begin_picks_numeric_columns_for_pearson_and_crosstab_for_text_tables() {
        let cols: Vec<String> = ["city", "house_age", "rooms", "population"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
            test_fact("rooms", "DOUBLE"),
            test_fact("population", "BIGINT"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("rooms"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("numeric table begins");
        assert_eq!(draft.value("columns"), Some("rooms, house_age, population"));
        assert_eq!(draft.value("method"), None);

        // Switching to crosstab trims to the first two columns.
        let mut trimmed = draft;
        set_method(&mut trimmed, "crosstab");
        assert_eq!(trimmed.value("method"), Some("crosstab"));
        assert_eq!(trimmed.value("columns"), Some("rooms, house_age"));

        // A table of text columns falls back to crosstab.
        let text_cols: Vec<String> = ["city", "region"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let text_facts = vec![test_fact("city", "VARCHAR"), test_fact("region", "VARCHAR")];
        let text_draft = begin(&Begin {
            start: Start::Cell,
            table: Some("places"),
            column: Some("city"),
            columns: &text_cols,
            facts: &text_facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("text table begins");
        assert_eq!(text_draft.value("method"), Some("crosstab"));
        assert_eq!(text_draft.value("columns"), Some("city, region"));
    }
}
