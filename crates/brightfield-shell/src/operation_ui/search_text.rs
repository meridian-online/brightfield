//! `search-text` in the window: rank rows whose text matches a full-text
//! search query using DuckDB's `fts` extension (BM25), best match first, asked
//! in a form in the inspector's Operation section.
//!
//! It has no key. It starts from "Search text" on a column header's menu, from
//! the Model ribbon tab, from the Data menu, or from the palette.

use meridian_design::spacing;

use super::form::{
    available_columns, bool_toggle, caption, choice_row, column_checklist, format_column_list,
    free_column_name, is_numeric_column, list_contains, note, parse_column_list, scroll_form,
    stepped_int_field, text_field, toggle_in_table_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// The id of the form's `query` text field.
pub const QUERY_FIELD: &str = "search-text-query";
/// The id of the form's optional `limit` stepped integer field.
pub const LIMIT_FIELD: &str = "search-text-limit";
/// The id of the form's `score_column` text field.
pub const SCORE_COLUMN_FIELD: &str = "search-text-score-column";

const STOP_WORDS: [(&str, &str); 2] = [("english", "English"), ("none", "None")];

const STEMMERS: [&str; 37] = [
    "none",
    "arabic",
    "armenian",
    "basque",
    "catalan",
    "czech",
    "danish",
    "dutch",
    "dutch_porter",
    "english",
    "esperanto",
    "estonian",
    "finnish",
    "french",
    "german",
    "greek",
    "hindi",
    "hungarian",
    "indonesian",
    "irish",
    "italian",
    "lithuanian",
    "nepali",
    "norwegian",
    "persian",
    "polish",
    "porter",
    "portuguese",
    "romanian",
    "russian",
    "serbian",
    "sesotho",
    "spanish",
    "swedish",
    "tamil",
    "turkish",
    "yiddish",
];

fn active_stemmer(draft: &Draft) -> &str {
    draft
        .value("stemmer")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("english")
}

fn active_stop_words(draft: &Draft) -> &'static str {
    match draft.value("stop_words").map(str::trim) {
        Some("none") => "none",
        _ => "english",
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("search-text")))?;
    let initial_col = b
        .column
        .filter(|col| list_contains(b.columns, col))
        .map(str::to_string)
        .or_else(|| b.columns.iter().find(|c| !is_numeric_column(b, c)).cloned())
        .or_else(|| b.columns.first().cloned())
        .ok_or_else(|| format!("{} needs at least one column.", super::title("search-text")))?;
    let mut draft = Draft::empty("search-text");
    draft.on = Some(table.to_string());
    draft.set("columns", format_column_list(&[initial_col]));
    if list_contains(b.columns, "score") {
        draft.set("score_column", free_column_name("score", b.columns));
    }
    Ok(draft)
}

fn draw_stemmer_combo(ui: &mut egui::Ui, draft: &mut Draft) -> bool {
    let mut changed = false;
    let current = active_stemmer(draft).to_string();
    let font = ui_font();
    egui::ComboBox::from_id_salt("search-text-stemmer")
        .selected_text(egui::RichText::new(&current).font(font.clone()))
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            for &lang in &STEMMERS {
                if ui
                    .selectable_label(
                        current == lang,
                        egui::RichText::new(lang).font(font.clone()),
                    )
                    .clicked()
                    && current != lang
                {
                    if lang == "english" {
                        draft.set("stemmer", String::new());
                    } else {
                        draft.set("stemmer", lang.to_string());
                    }
                    changed = true;
                }
            }
        });
    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let columns = available_columns(cx);
    scroll_form(ui, "search-text-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SEARCH QUERY");
        if let Some(next) = text_field(ui, draft, "query", QUERY_FIELD, "words to look for") {
            draft.set("query", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Words are found only between spaces or punctuation, so Chinese or Japanese text \
             matches as whole runs. Uses the fts DuckDB extension (loaded before preview locks).",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS TO SEARCH");
        let selected = parse_column_list(draft.value("columns").unwrap_or_default());
        if let Some(clicked) = column_checklist(ui, cx, "search-text-columns", &columns, &selected)
        {
            let next = toggle_in_table_order(
                draft.value("columns").unwrap_or_default(),
                &clicked,
                &columns,
            );
            draft.set("columns", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MATCHING");
        let match_all = draft.value("match_all").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Require every word (match all)", match_all) {
            draft.set(
                "match_all",
                if next {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "MAX RESULTS (OPTIONAL)");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "limit",
                id: LIMIT_FIELD,
                prefix: "Top",
                suffix: "matches",
                hint: "all matches",
                bounds: (1, 100_000),
            },
        ) {
            draft.set("limit", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "STEMMER");
        if draw_stemmer_combo(ui, draft) {
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "STOP WORDS");
        let stop_words = active_stop_words(draft);
        if let Some(chosen) = choice_row(ui, &STOP_WORDS, stop_words) {
            draft.set(
                "stop_words",
                if chosen == "english" {
                    String::new()
                } else {
                    chosen.to_string()
                },
            );
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SCORE COLUMN");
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
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "search-text",
    verb: "search-text",
    stage: Stage::Model,
    icon: "search",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "searched",
        from: By::Nothing,
        with_by: false,
    },
};

/// `search-text`'s slot.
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
            long_name: "search-text".to_string(),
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
    fn begin_picks_cursor_column_and_avoids_clashing_score_column() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let cols = vec!["title".to_string(), "body".to_string(), "score".to_string()];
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
        assert_eq!(draft.value("columns"), Some("body"));
        assert_eq!(draft.value("query"), None);
        assert_eq!(draft.value("score_column"), Some("score_2"));
        assert_eq!(active_stemmer(&draft), "english");
        assert_eq!(active_stop_words(&draft), "english");
    }
}
