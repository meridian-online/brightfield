//! `train-text-classifier` in the window: learn one average vector per label
//! from labelled example texts, producing a model table (`label`, `examples`,
//! `centroid`, `model_id`) that `classify-text` reads.
//!
//! It has no key. It starts from "Train a text classifier" on a column
//! header's menu, from the Model ribbon tab, from the Data menu, or from the
//! palette.

use meridian_design::spacing;

use super::form::{
    available_columns, caption, column_single_select, is_numeric_column, list_contains, note,
    scroll_form,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

fn looks_like_label(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "label"
            | "labels"
            | "category"
            | "categories"
            | "class"
            | "topic"
            | "tag"
            | "sentiment"
            | "target"
            | "kind"
            | "type"
            | "group"
    ) || lower.ends_with("_label")
        || lower.ends_with("_category")
        || lower.ends_with("_class")
        || lower.ends_with("_topic")
}

fn looks_like_text(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "text"
            | "body"
            | "content"
            | "description"
            | "message"
            | "review"
            | "title"
            | "headline"
            | "comment"
            | "summary"
            | "note"
            | "sentence"
            | "document"
    ) || lower.ends_with("_text")
        || lower.ends_with("_body")
}

fn propose_columns(b: &Begin<'_>) -> Result<(String, String), String> {
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns: a text column and a label column.",
            super::title("train-text-classifier")
        ));
    }
    let cursor = b.column.filter(|col| list_contains(b.columns, col));
    let other_non_numeric = |skip: &str, pred: fn(&str) -> bool| {
        b.columns
            .iter()
            .find(|c| !c.eq_ignore_ascii_case(skip) && pred(c))
            .or_else(|| {
                b.columns
                    .iter()
                    .find(|c| !c.eq_ignore_ascii_case(skip) && !is_numeric_column(b, c))
            })
            .or_else(|| b.columns.iter().find(|c| !c.eq_ignore_ascii_case(skip)))
            .cloned()
    };

    if let Some(cur) = cursor {
        if looks_like_label(cur) {
            if let Some(text_col) = other_non_numeric(cur, looks_like_text) {
                return Ok((text_col, cur.to_string()));
            }
        }
        let label_col = other_non_numeric(cur, looks_like_label)
            .expect("at least two columns guarantees a disjoint label column");
        return Ok((cur.to_string(), label_col));
    }

    let text_col = b
        .columns
        .iter()
        .find(|c| looks_like_text(c))
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !looks_like_label(c) && !is_numeric_column(b, c))
        })
        .unwrap_or(&b.columns[0])
        .clone();
    let label_col = other_non_numeric(&text_col, looks_like_label)
        .expect("at least two columns guarantees a disjoint label column");
    Ok((text_col, label_col))
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("train-text-classifier")
        )
    })?;
    let (column, label_column) = propose_columns(b)?;
    let mut draft = Draft::empty("train-text-classifier");
    draft.on = Some(table.to_string());
    draft.set("column", column);
    draft.set("label_column", label_column);
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let columns = available_columns(cx);
    scroll_form(ui, "train-text-classifier-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEXT COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "train-text-classifier-column",
            &columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "LABEL COLUMN");
        let label_now = draft.value("label_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "train-text-classifier-label",
            &columns,
            label_now.as_deref(),
            None,
        ) {
            draft.set("label_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Produces a model table (label, examples, centroid, model_id) rather than a \
             labelled copy. Pass it to Classify text to label new rows. Uses the subtoken \
             DuckDB extension (loaded before preview locks).",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "train-text-classifier",
    verb: "train-text-classifier",
    stage: Stage::Model,
    icon: "flask",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "classifier",
        from: By::Name("label_column"),
        with_by: false,
    },
};

/// `train-text-classifier`'s slot.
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
            long_name: "train-text-classifier".to_string(),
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
    fn begin_proposes_disjoint_text_and_label_columns() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["id".to_string(), "body".to_string(), "topic".to_string()];

        let on_body = begin(&Begin {
            start: Start::Cell,
            table: Some("articles"),
            column: Some("body"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins on body");
        assert_eq!(on_body.value("column"), Some("body"));
        assert_eq!(on_body.value("label_column"), Some("topic"));

        let on_topic = begin(&Begin {
            start: Start::Cell,
            table: Some("articles"),
            column: Some("topic"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins on topic");
        assert_eq!(on_topic.value("column"), Some("body"));
        assert_eq!(on_topic.value("label_column"), Some("topic"));
    }

    #[test]
    fn begin_refuses_single_column_table() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["body".to_string()];
        let err = begin(&Begin {
            start: Start::Cell,
            table: Some("articles"),
            column: Some("body"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect_err("single column refused");
        assert!(err.contains("at least two columns"), "{err}");
    }
}
