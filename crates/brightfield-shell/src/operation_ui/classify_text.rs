//! `classify-text` in the window: label each row of a text column using either
//! a trained model table from `train-text-classifier` (`model` role) or two or
//! more typed category names (`categories`), never both, with a cosine
//! similarity score.
//!
//! It has no key. It starts from "Classify text" on a column header's menu,
//! from the Model ribbon tab, from the Data menu, or from the palette.

use meridian_design::spacing;

use super::form::{
    available_columns, caption, choice_row, column_single_select, free_column_name, list_contains,
    note, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

/// The id of the form's `categories` text field.
pub const CATEGORIES_FIELD: &str = "classify-text-categories";
/// The id of the form's `into` output category column text field.
pub const INTO_FIELD: &str = "classify-text-into";
/// The id of the form's `score_column` text field.
pub const SCORE_COLUMN_FIELD: &str = "classify-text-score-column";

/// Fixed columns produced by every `train-text-classifier` step.
pub(crate) const CLASSIFIER_MODEL_COLUMNS: [&str; 4] =
    ["label", "examples", "centroid", "model_id"];

const MODES: [(&str, &str); 2] = [("categories", "Category names"), ("model", "Trained model")];

/// Current optional `model` table read by `draft`, if any.
fn model_table_of(draft: &Draft) -> Option<&str> {
    draft
        .reads
        .iter()
        .find(|(role, _)| role == "model")
        .map(|(_, table)| table.as_str())
}

/// Whether `columns` match the shape of a table produced by
/// `train-text-classifier` (`label`, `centroid`, `model_id`).
fn looks_like_classifier_model(columns: &[String]) -> bool {
    list_contains(columns, "label")
        && list_contains(columns, "centroid")
        && list_contains(columns, "model_id")
}

/// Attach `table` under arc's optional `model` role and clear `categories`,
/// which arc forbids alongside a `model` table.
pub(crate) fn set_model_table(draft: &mut Draft, table: &str) {
    draft.form_mode = Some("model");
    draft.reads.retain(|(role, _)| role != "model");
    draft.reads.push(("model".to_string(), table.to_string()));
    draft.set("categories", String::new());
}

/// Remove arc's optional `model` role so `categories` can be used instead.
pub(crate) fn clear_model_table(draft: &mut Draft) {
    draft.form_mode = Some("categories");
    draft.reads.retain(|(role, _)| role != "model");
}

fn active_mode(draft: &Draft) -> &'static str {
    match draft.form_mode {
        Some("model") => "model",
        Some("categories") => "categories",
        _ if model_table_of(draft).is_some() => "model",
        _ => "categories",
    }
}

fn candidate_models(draft: &Draft, cx: &FormCx<'_>) -> Vec<String> {
    let base = draft.on.as_deref().unwrap_or_default();
    let mut ranked: Vec<(&str, bool)> = cx
        .other_tables
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case(base))
        .map(|(name, cols)| (name.as_str(), looks_like_classifier_model(cols)))
        .collect();
    ranked.sort_by_key(|(_, is_model)| !*is_model);
    let mut names: Vec<String> = ranked
        .into_iter()
        .map(|(name, _)| name.to_string())
        .collect();
    if let Some(current) = model_table_of(draft) {
        if !list_contains(&names, current) {
            names.push(current.to_string());
        }
    }
    names
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("classify-text")))?;
    let mut draft = Draft::empty("classify-text");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    if list_contains(b.columns, "category") {
        draft.set("into", free_column_name("category", b.columns));
    }
    if list_contains(b.columns, "score") {
        let mut taken = b.columns.to_vec();
        if let Some(into) = draft.value("into") {
            taken.push(into.to_string());
        }
        draft.set("score_column", free_column_name("score", &taken));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let columns = available_columns(cx);
    let candidates = candidate_models(draft, cx);
    let mode_now = active_mode(draft);

    scroll_form(ui, "classify-text-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEXT COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "classify-text-column",
            &columns,
            col_now.as_deref(),
            None,
        ) {
            draft.set("column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CLASSIFY WITH");
        if let Some(chosen) = choice_row(ui, &MODES, mode_now) {
            if chosen == "model" {
                draft.form_mode = Some("model");
                draft.set("categories", String::new());
                if model_table_of(draft).is_none() {
                    if let Some(first) = candidates.first() {
                        set_model_table(draft, first);
                    }
                }
            } else {
                clear_model_table(draft);
            }
            changed = true;
        }

        if active_mode(draft) == "model" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "MODEL TABLE");
            if candidates.is_empty() {
                note(
                    ui,
                    cx,
                    "No other table is available yet. Run Train a text classifier first to make \
                     a model table, or switch to Category names.",
                );
            } else {
                let current_model = model_table_of(draft).map(str::to_string);
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "classify-text-model-table",
                    &candidates,
                    current_model.as_deref(),
                    None,
                ) {
                    set_model_table(draft, &picked);
                    changed = true;
                }
                note(
                    ui,
                    cx,
                    "Reads a model table made by Train a text classifier (label, examples, \
                     centroid, model_id).",
                );
            }
        } else {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "CATEGORIES (TWO OR MORE)");
            if let Some(next) = text_field(
                ui,
                draft,
                "categories",
                CATEGORIES_FIELD,
                "sport and games, finance, technology",
            ) {
                clear_model_table(draft);
                draft.set("categories", next);
                changed = true;
            }
            note(
                ui,
                cx,
                "Comma-separated names (or a JSON list). Descriptive words work better than \
                 short codes.",
            );
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT COLUMNS");
        if let Some(next) = text_field(ui, draft, "into", INTO_FIELD, "category (default)") {
            draft.set("into", next);
            changed = true;
        }
        ui.add_space(spacing::SPACE_2);
        if let Some(next) = text_field(
            ui,
            draft,
            "score_column",
            SCORE_COLUMN_FIELD,
            "score (default)",
        ) {
            draft.set("score_column", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Uses the subtoken DuckDB extension (loaded before preview locks). Score is cosine \
             similarity from -1 to 1.",
        );
    });

    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "classify-text",
    verb: "classify-text",
    stage: Stage::Model,
    icon: "tag",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "classified",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `classify-text`'s slot.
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
            long_name: "classify-text".to_string(),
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
    fn begin_avoids_clashing_category_and_score_columns() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec![
            "body".to_string(),
            "category".to_string(),
            "score".to_string(),
        ];
        let draft = begin(&Begin {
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
        .expect("begins");
        assert_eq!(draft.value("column"), Some("body"));
        assert_eq!(draft.value("into"), Some("category_2"));
        assert_eq!(draft.value("score_column"), Some("score_2"));
    }

    #[test]
    fn switching_between_model_and_categories_keeps_them_mutually_exclusive() {
        let mut draft = Draft::empty("classify-text");
        draft.on = Some("articles".to_string());
        draft.set("column", "body".to_string());
        draft.set("categories", "sport, finance".to_string());

        set_model_table(&mut draft, "topic_model");
        assert_eq!(model_table_of(&draft), Some("topic_model"));
        assert_eq!(draft.value("categories"), Some(""));

        clear_model_table(&mut draft);
        assert_eq!(model_table_of(&draft), None);
    }

    #[test]
    fn classifier_model_tables_rank_ahead_of_other_tables() {
        let mut draft = Draft::empty("classify-text");
        draft.on = Some("articles".to_string());
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["id".to_string(), "body".to_string()];
        let begin = Begin {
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
        };
        let other_tables = vec![
            (
                "articles_embedded_body".to_string(),
                vec![
                    "id".to_string(),
                    "body".to_string(),
                    "embedding".to_string(),
                ],
            ),
            (
                "articles_classifier_topic".to_string(),
                CLASSIFIER_MODEL_COLUMNS
                    .iter()
                    .map(|c| (*c).to_string())
                    .collect(),
            ),
        ];
        let cx = FormCx {
            begin: &begin,
            answer: None,
            other_tables: &other_tables,
            protocol_dir: None,
            mode: crate::design::Mode::Light,
        };
        assert_eq!(
            candidate_models(&draft, &cx),
            vec![
                "articles_classifier_topic".to_string(),
                "articles_embedded_body".to_string(),
            ]
        );
    }
}
