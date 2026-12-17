//! `tokenise-text` in the window: split text into word tokens or n-grams, stem
//! words with a Snowball stemmer, or compute per-document TF-IDF term weights,
//! asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-l` on a cell, from "Tokenise text" on a column header's
//! menu, from the Model ribbon tab, from the Data menu, or from the palette.
//! `standard` tokenisation and Snowball stemming use DuckDB's `fts` extension
//! (loaded before preview locks); `whitespace` and `regex` tokenisation without
//! stemming run purely with built-in DuckDB SQL.

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, free_column_name, list_contains, note,
    scroll_form, stepped_int_field, text_field, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

const MODES: [(&str, &str); 4] = [
    ("tokens", "tokens"),
    ("stem", "stem"),
    ("ngrams", "n-grams"),
    ("tfidf", "TF-IDF"),
];

const TOKENIZERS: [(&str, &str); 3] = [
    ("standard", "standard (fts)"),
    ("whitespace", "whitespace"),
    ("regex", "regex"),
];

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

const TFIDF_METRIC_COLUMNS: [&str; 5] = ["term_count", "tf", "df", "idf", "tfidf"];

/// The id of the form's `pattern` regex text field.
pub const PATTERN_FIELD: &str = "tokenise-text-pattern";
/// The id of the form's `stop_words` text field.
pub const STOP_WORDS_FIELD: &str = "tokenise-text-stop-words";
/// The id of the form's `min_length` stepped integer field.
pub const MIN_LENGTH_FIELD: &str = "tokenise-text-min-length";
/// The id of the form's `n` n-gram width stepped integer field.
pub const N_FIELD: &str = "tokenise-text-n";
/// The id of the form's `into` output column text field (`stem` mode).
pub const INTO_FIELD: &str = "tokenise-text-into";
/// The id of the form's `token_column` text field.
pub const TOKEN_COLUMN_FIELD: &str = "tokenise-text-token-column";
/// The id of the form's `position_column` text field.
pub const POSITION_COLUMN_FIELD: &str = "tokenise-text-position-column";

fn active_mode(draft: &Draft) -> &'static str {
    match draft.value("mode").map(str::trim) {
        Some("stem") => "stem",
        Some("ngrams") => "ngrams",
        Some("tfidf") => "tfidf",
        _ => "tokens",
    }
}

fn active_tokenizer(draft: &Draft) -> &'static str {
    match draft.value("tokenizer").map(str::trim) {
        Some("whitespace") => "whitespace",
        Some("regex") => "regex",
        _ => "standard",
    }
}

fn active_stemmer(draft: &Draft) -> &str {
    draft
        .value("stemmer")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("none")
}

fn is_tfidf_metric(name: &str) -> bool {
    TFIDF_METRIC_COLUMNS
        .iter()
        .any(|m| name.eq_ignore_ascii_case(m))
}

fn default_id_column(source_col: &str, columns: &[String]) -> Option<String> {
    let valid = |c: &String| !is_tfidf_metric(c);
    // Prefer an `id` / `*_id` column other than the text column.
    columns
        .iter()
        .find(|c| {
            !c.eq_ignore_ascii_case(source_col)
                && valid(c)
                && (c.eq_ignore_ascii_case("id") || c.to_ascii_lowercase().ends_with("_id"))
        })
        .or_else(|| {
            columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(source_col) && valid(c))
        })
        .or_else(|| columns.iter().find(|c| valid(c)))
        .cloned()
}

fn ensure_free_token_and_position_columns(draft: &mut Draft, existing: &[String]) {
    let mode = active_mode(draft);
    if mode == "stem" {
        return;
    }
    if mode == "tfidf" {
        let id_col = draft.value("id_column").unwrap_or_default().trim();
        let tok = draft
            .value("token_column")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("token");
        if tok.eq_ignore_ascii_case(id_col) || is_tfidf_metric(tok) {
            let mut forbidden: Vec<String> = TFIDF_METRIC_COLUMNS
                .iter()
                .map(|s| (*s).to_string())
                .collect();
            if !id_col.is_empty() {
                forbidden.push(id_col.to_string());
            }
            draft.set("token_column", free_column_name("term", &forbidden));
        }
        return;
    }
    let tok_set = draft
        .value("token_column")
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let tok_name = if let Some(t) = tok_set {
        t.to_string()
    } else if list_contains(existing, "token") {
        let free = free_column_name("token", existing);
        draft.set("token_column", free.clone());
        free
    } else {
        "token".to_string()
    };
    let pos_set = draft
        .value("position_column")
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if pos_set.is_none()
        && (list_contains(existing, "position") || tok_name.eq_ignore_ascii_case("position"))
    {
        let mut taken = existing.to_vec();
        taken.push(tok_name);
        draft.set("position_column", free_column_name("position", &taken));
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("tokenise-text")))?;
    let mut draft = Draft::empty("tokenise-text");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    ensure_free_token_and_position_columns(&mut draft, b.columns);
    Ok(draft)
}

/// Switch `tokenise-text` mode, clearing mode-forbidden arguments and seeding
/// required values (`stemmer`/`into` for `stem`, `n` for `ngrams`, `id_column`
/// for `tfidf`).
fn set_mode(draft: &mut Draft, mode: &'static str, existing: &[String]) {
    if mode == "tokens" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    let col = draft
        .value("column")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("text")
        .to_string();

    match mode {
        "stem" => {
            for key in [
                "tokenizer",
                "pattern",
                "stop_words",
                "min_length",
                "n",
                "id_column",
                "token_column",
                "position_column",
                "keep_empty",
            ] {
                draft.set(key, String::new());
            }
            if active_stemmer(draft) == "none" {
                draft.set("stemmer", "english".to_string());
            }
            if draft.value("into").is_none_or(|v| v.trim().is_empty()) {
                draft.set("into", free_column_name(&format!("{col}_stem"), existing));
            }
        }
        "tokens" => {
            for key in ["into", "keep_source", "n", "id_column"] {
                draft.set(key, String::new());
            }
            ensure_free_token_and_position_columns(draft, existing);
        }
        "ngrams" => {
            for key in ["into", "keep_source", "id_column"] {
                draft.set(key, String::new());
            }
            if draft.value("n").is_none_or(|v| v.trim().is_empty()) {
                draft.set("n", "2".to_string());
            }
            ensure_free_token_and_position_columns(draft, existing);
        }
        "tfidf" => {
            for key in ["into", "keep_source", "n", "position_column", "keep_empty"] {
                draft.set(key, String::new());
            }
            if draft.value("id_column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(id_col) = default_id_column(&col, existing) {
                    draft.set("id_column", id_col);
                }
            }
            ensure_free_token_and_position_columns(draft, existing);
        }
        _ => {}
    }
}

fn set_tokenizer(draft: &mut Draft, tokenizer: &'static str) {
    if tokenizer == "standard" {
        draft.set("tokenizer", String::new());
    } else {
        draft.set("tokenizer", tokenizer.to_string());
    }
    if tokenizer == "regex" {
        if draft.value("pattern").is_none_or(|v| v.trim().is_empty()) {
            draft.set("pattern", "[a-z0-9]+".to_string());
        }
    } else {
        draft.set("pattern", String::new());
    }
}

fn needs_fts(draft: &Draft) -> bool {
    active_mode(draft) == "stem"
        || active_tokenizer(draft) == "standard"
        || active_stemmer(draft) != "none"
}

fn draw_stemmer_combo(ui: &mut egui::Ui, draft: &mut Draft, allow_none: bool) -> bool {
    let mut changed = false;
    let current = active_stemmer(draft).to_string();
    let font = ui_font();
    egui::ComboBox::from_id_salt("tokenise-text-stemmer")
        .selected_text(egui::RichText::new(&current).font(font.clone()))
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            for &lang in &STEMMERS {
                if !allow_none && lang == "none" {
                    continue;
                }
                if ui
                    .selectable_label(
                        current == lang,
                        egui::RichText::new(lang).font(font.clone()),
                    )
                    .clicked()
                    && current != lang
                {
                    if lang == "none" {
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

fn set_source_column(draft: &mut Draft, new_col: String, existing: &[String]) {
    let prev_col = draft
        .value("column")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("text")
        .to_string();
    draft.set("column", new_col.clone());
    match active_mode(draft) {
        "stem" => {
            let cur_into = draft.value("into").unwrap_or_default().trim().to_string();
            let prev_default = free_column_name(&format!("{prev_col}_stem"), existing);
            if cur_into.is_empty() || cur_into.eq_ignore_ascii_case(&prev_default) {
                draft.set(
                    "into",
                    free_column_name(&format!("{new_col}_stem"), existing),
                );
            }
        }
        "tfidf" => {
            let cur_id = draft.value("id_column").unwrap_or_default().trim();
            if cur_id.is_empty() || cur_id.eq_ignore_ascii_case(&new_col) {
                if let Some(id_col) = default_id_column(&new_col, existing) {
                    draft.set("id_column", id_col);
                }
            }
            ensure_free_token_and_position_columns(draft, existing);
        }
        _ => {}
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "tokenise-text-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TEXT COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "tokenise-text-column",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            set_source_column(draft, col, cx.begin.columns);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = active_mode(draft);
        if let Some(chosen) = choice_row(ui, &MODES, mode) {
            set_mode(draft, chosen, cx.begin.columns);
            changed = true;
        }

        let mode = active_mode(draft);
        if needs_fts(draft) {
            note(
                ui,
                cx,
                "Uses the fts DuckDB extension (loaded before preview locks).",
            );
        } else {
            note(
                ui,
                cx,
                "Runs with built-in DuckDB SQL (no extension needed).",
            );
        }

        if mode == "stem" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "SNOWBALL STEMMER");
            if draw_stemmer_combo(ui, draft, false) {
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "OUTPUT COLUMN");
            if let Some(next) = text_field(ui, draft, "into", INTO_FIELD, "stemmed column name") {
                draft.set("into", next);
                changed = true;
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "NORMALISATION");
            let lowercase = draft.value("lowercase").map(str::trim) != Some("false");
            if let Some(next) = bool_toggle(ui, cx, "Lowercase text", lowercase) {
                draft.set(
                    "lowercase",
                    if next {
                        String::new()
                    } else {
                        "false".to_string()
                    },
                );
                changed = true;
            }
            let strip_accents = draft.value("strip_accents").map(str::trim) == Some("true");
            if let Some(next) = bool_toggle(ui, cx, "Strip diacritics / accents", strip_accents) {
                draft.set(
                    "strip_accents",
                    if next {
                        "true".to_string()
                    } else {
                        String::new()
                    },
                );
                changed = true;
            }
            let keep_source = draft.value("keep_source").map(str::trim) != Some("false");
            if let Some(next) = bool_toggle(ui, cx, "Keep source text column", keep_source) {
                draft.set(
                    "keep_source",
                    if next {
                        String::new()
                    } else {
                        "false".to_string()
                    },
                );
                changed = true;
            }
            return;
        }

        if mode == "tfidf" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "DOCUMENT ID COLUMN");
            let id_now = draft.value("id_column").map(str::to_string);
            if let Some(Some(id_col)) = column_single_select(
                ui,
                cx,
                "tokenise-text-id-column",
                cx.begin.columns,
                id_now.as_deref(),
                None,
            ) {
                draft.set("id_column", id_col);
                ensure_free_token_and_position_columns(draft, cx.begin.columns);
                changed = true;
            }
        }

        if mode == "ngrams" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "N-GRAM SIZE");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "n",
                    id: N_FIELD,
                    prefix: "Consecutive tokens",
                    suffix: "",
                    hint: "2",
                    bounds: (2, 10),
                },
            ) {
                draft.set("n", next);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TOKENISER");
        let tokenizer = active_tokenizer(draft);
        if let Some(chosen) = choice_row(ui, &TOKENIZERS, tokenizer) {
            set_tokenizer(draft, chosen);
            changed = true;
        }

        if active_tokenizer(draft) == "regex" {
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "REGEX PATTERN");
            if let Some(next) = text_field(ui, draft, "pattern", PATTERN_FIELD, "[a-z0-9]+") {
                draft.set("pattern", next);
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "NORMALISATION AND FILTERING");
        let lowercase = draft.value("lowercase").map(str::trim) != Some("false");
        if let Some(next) = bool_toggle(ui, cx, "Lowercase text", lowercase) {
            draft.set(
                "lowercase",
                if next {
                    String::new()
                } else {
                    "false".to_string()
                },
            );
            changed = true;
        }
        let strip_accents = draft.value("strip_accents").map(str::trim) == Some("true");
        if let Some(next) = bool_toggle(ui, cx, "Strip diacritics / accents", strip_accents) {
            draft.set(
                "strip_accents",
                if next {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "STEMMER (OPTIONAL)");
        if draw_stemmer_combo(ui, draft, true) {
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "STOP WORDS (OPTIONAL)");
        if let Some(next) = text_field(ui, draft, "stop_words", STOP_WORDS_FIELD, "the, and, of") {
            draft.set("stop_words", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        caption(ui, cx, "MINIMUM TOKEN LENGTH (OPTIONAL)");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "min_length",
                id: MIN_LENGTH_FIELD,
                prefix: "At least",
                suffix: "chars",
                hint: "any",
                bounds: (1, 100),
            },
        ) {
            draft.set("min_length", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "OUTPUT COLUMNS");
        if let Some(next) = text_field(
            ui,
            draft,
            "token_column",
            TOKEN_COLUMN_FIELD,
            "token (default)",
        ) {
            draft.set("token_column", next);
            changed = true;
        }

        if mode != "tfidf" {
            ui.add_space(spacing::SPACE_2);
            if let Some(next) = text_field(
                ui,
                draft,
                "position_column",
                POSITION_COLUMN_FIELD,
                "position (default)",
            ) {
                draft.set("position_column", next);
                changed = true;
            }
            let keep_empty = draft.value("keep_empty").map(str::trim) == Some("true");
            if let Some(next) = bool_toggle(ui, cx, "Keep rows with no tokens", keep_empty) {
                draft.set(
                    "keep_empty",
                    if next {
                        "true".to_string()
                    } else {
                        String::new()
                    },
                );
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
    long_name: "tokenise-text",
    verb: "tokenise-text",
    stage: Stage::Model,
    icon: "list-details",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "tokenised",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `tokenise-text`'s slot.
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
            long_name: "tokenise-text".to_string(),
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
    fn mode_and_tokenizer_switches_clear_forbidden_arguments() {
        let cols = vec!["doc_id".to_string(), "body".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("docs"),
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
        assert!(needs_fts(&draft));

        // Switching to whitespace drops fts requirement.
        set_tokenizer(&mut draft, "whitespace");
        assert!(!needs_fts(&draft));

        // Switching to regex seeds pattern and keeps fts off.
        set_tokenizer(&mut draft, "regex");
        assert_eq!(draft.value("pattern"), Some("[a-z0-9]+"));
        assert!(!needs_fts(&draft));

        // Switching to ngrams seeds n=2.
        draft.set("stop_words", "the, and".to_string());
        draft.set("min_length", "2".to_string());
        set_mode(&mut draft, "ngrams", &cols);
        assert_eq!(draft.value("n"), Some("2"));

        // Switching to tfidf seeds doc_id, clears n/position_column/keep_empty.
        draft.set("keep_empty", "true".to_string());
        set_mode(&mut draft, "tfidf", &cols);
        assert_eq!(draft.value("id_column"), Some("doc_id"));
        assert_eq!(draft.value("n"), Some(""));
        assert_eq!(draft.value("position_column"), Some(""));
        assert_eq!(draft.value("keep_empty"), Some(""));

        // Switching to stem clears tokeniser args, seeds english stemmer and into.
        set_mode(&mut draft, "stem", &cols);
        assert_eq!(draft.value("stemmer"), Some("english"));
        assert_eq!(draft.value("into"), Some("body_stem"));
        assert_eq!(draft.value("tokenizer"), Some(""));
        assert_eq!(draft.value("pattern"), Some(""));
        assert_eq!(draft.value("stop_words"), Some(""));
        assert_eq!(draft.value("min_length"), Some(""));
        assert_eq!(draft.value("id_column"), Some(""));
        assert!(needs_fts(&draft));
    }

    #[test]
    fn begin_avoids_clashing_with_existing_token_and_position_columns() {
        let cols = vec![
            "token".to_string(),
            "position".to_string(),
            "body".to_string(),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("docs"),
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
        assert_eq!(draft.value("token_column"), Some("token_2"));
        assert_eq!(draft.value("position_column"), Some("position_2"));
    }

    #[test]
    fn changing_source_column_updates_auto_stem_into_and_tfidf_id_column() {
        let cols = vec![
            "doc_id".to_string(),
            "title".to_string(),
            "body".to_string(),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("docs"),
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

        set_mode(&mut draft, "stem", &cols);
        assert_eq!(draft.value("into"), Some("body_stem"));
        set_source_column(&mut draft, "title".to_string(), &cols);
        assert_eq!(draft.value("into"), Some("title_stem"));

        // Custom user-typed `into` stays untouched when changing column.
        draft.set("into", "custom_out".to_string());
        set_source_column(&mut draft, "body".to_string(), &cols);
        assert_eq!(draft.value("into"), Some("custom_out"));

        // Switching to tfidf and picking the current `id_column` as text column re-picks `id_column`.
        set_mode(&mut draft, "tfidf", &cols);
        assert_eq!(draft.value("id_column"), Some("doc_id"));
        set_source_column(&mut draft, "doc_id".to_string(), &cols);
        assert_eq!(draft.value("id_column"), Some("title"));
    }
}
