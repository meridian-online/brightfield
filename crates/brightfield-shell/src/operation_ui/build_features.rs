//! `build-features` in the window: add model features or training row weights
//! across five modes (`scale`, `encode`, `lag_roll`, `weight_rows`, `bin`),
//! asked in a form in the inspector's Operation section.
//!
//! It starts from `x` on a cell, from "Build features for a model" on a column
//! header's menu, from the Model ribbon tab, or from the palette. It opens in
//! `scale` mode with a numeric column selected so the preview runs live at
//! once, clears every mode-forbidden parameter when switching modes, and Enter
//! keeps the step (`<table>_features`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, format_column_list,
    is_numeric_column, is_temporal_column, note, parse_column_list, scroll_form, stepped_int_field,
    text_field, toggle_in_pick_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 5] = [
    ("scale", "scale"),
    ("encode", "encode"),
    ("lag_roll", "lag & roll"),
    ("weight_rows", "weight rows"),
    ("bin", "bin"),
];

const SCALERS: [(&str, &str); 4] = [
    ("zscore", "z-score"),
    ("minmax", "min-max"),
    ("robust", "robust IQR"),
    ("log1p", "log1p"),
];

const ENCODINGS: [(&str, &str); 2] = [("frequency", "frequency"), ("one_hot", "one-hot")];

const WEIGHT_SCHEMES: [(&str, &str); 2] =
    [("balanced", "balanced"), ("equal_total", "equal total")];

const BIN_STRATEGIES: [(&str, &str); 2] = [("quantile", "quantile"), ("width", "equal width")];

/// The id of the form's `suffix` text field.
pub const SUFFIX_FIELD: &str = "build-features-suffix";

/// The id of the form's `categories` text field.
pub const CATEGORIES_FIELD: &str = "build-features-categories";

/// The id of the form's `prefix` text field.
pub const PREFIX_FIELD: &str = "build-features-prefix";

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "build-features-into";

/// The id of the form's `partition_by` text field.
pub const PARTITION_BY_FIELD: &str = "build-features-partition-by";

/// The id of the form's `order_by` text field.
pub const ORDER_BY_FIELD: &str = "build-features-order-by";

/// The id of the form's `lags` text field.
pub const LAGS_FIELD: &str = "build-features-lags";

/// The id of the form's `windows` text field.
pub const WINDOWS_FIELD: &str = "build-features-windows";

/// The id of the form's `buckets` stepped integer field.
pub const BUCKETS_FIELD: &str = "build-features-buckets";

fn looks_like_time(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("date")
        || lower.contains("time")
        || lower.ends_with("_at")
        || lower == "day"
        || lower == "month"
        || lower == "year"
        || lower == "period"
}

fn default_order_column<'a>(b: &'a Begin<'_>) -> Option<&'a str> {
    b.columns
        .iter()
        .find(|c| is_temporal_column(b, c))
        .or_else(|| b.columns.iter().find(|c| looks_like_time(c)))
        .or_else(|| b.columns.first())
        .map(String::as_str)
}

fn default_numeric_column(b: &Begin<'_>) -> Option<String> {
    if let Some(cur) = b.column {
        if b.facts.is_empty() || is_numeric_column(b, cur) {
            return Some(cur.to_string());
        }
    }
    b.columns
        .iter()
        .find(|c| is_numeric_column(b, c))
        .or_else(|| {
            b.column
                .and_then(|c| b.columns.iter().find(|k| k.eq_ignore_ascii_case(c)))
        })
        .or_else(|| b.columns.first())
        .cloned()
}

fn default_any_column(b: &Begin<'_>) -> Option<String> {
    b.column
        .map(str::to_string)
        .or_else(|| b.columns.first().cloned())
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("build-features")))?;
    let col = default_numeric_column(b).ok_or_else(|| {
        format!(
            "{} needs at least one column.",
            super::title("build-features")
        )
    })?;
    let mut draft = Draft::empty("build-features");
    draft.on = Some(table.to_string());
    draft.set("columns", format_column_list(&[col]));
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("scale")
}

fn scaler_of(draft: &Draft) -> &str {
    draft
        .value("scaler")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("zscore")
}

fn encoding_of(draft: &Draft) -> &str {
    draft
        .value("encoding")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("one_hot")
}

fn weight_scheme_of(draft: &Draft) -> &str {
    draft
        .value("weight_scheme")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("balanced")
}

fn bin_strategy_of(draft: &Draft) -> &str {
    draft
        .value("bin_strategy")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("quantile")
}

fn clear_keys(draft: &mut Draft, keys: &[&'static str]) {
    for &key in keys {
        draft.set(key, String::new());
    }
}

/// Switch `mode`, clearing every mode-forbidden key and seeding live-preview
/// defaults for the chosen mode (`mode_switches_clear_forbidden_arguments_and_seed_defaults`).
fn set_mode(draft: &mut Draft, mode: &str, b: &Begin<'_>) {
    if mode == "scale" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    let prev_col = draft
        .value("column")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .or_else(|| {
            parse_column_list(draft.value("columns").unwrap_or_default())
                .into_iter()
                .next()
        });
    match mode {
        "scale" => {
            clear_keys(
                draft,
                &[
                    "column",
                    "encoding",
                    "categories",
                    "prefix",
                    "into",
                    "order_by",
                    "lags",
                    "windows",
                    "weight_scheme",
                    "buckets",
                    "bin_strategy",
                ],
            );
            if parse_column_list(draft.value("columns").unwrap_or_default()).is_empty() {
                if let Some(col) = default_numeric_column(b).or(prev_col) {
                    draft.set("columns", format_column_list(&[col]));
                }
            }
            if scaler_of(draft) == "log1p" {
                draft.set("partition_by", String::new());
            }
        }
        "encode" => {
            clear_keys(
                draft,
                &[
                    "columns",
                    "scaler",
                    "suffix",
                    "partition_by",
                    "order_by",
                    "lags",
                    "windows",
                    "weight_scheme",
                    "buckets",
                    "bin_strategy",
                ],
            );
            if draft.value("column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = prev_col.or_else(|| default_any_column(b)) {
                    draft.set("column", col);
                }
            }
            // Default to `frequency` when switching in without categories so
            // preview stays live immediately.
            if draft
                .value("categories")
                .is_none_or(|v| v.trim().is_empty())
            {
                draft.set("encoding", "frequency".to_string());
                draft.set("categories", String::new());
                draft.set("prefix", String::new());
            }
        }
        "lag_roll" => {
            clear_keys(
                draft,
                &[
                    "column",
                    "scaler",
                    "suffix",
                    "encoding",
                    "categories",
                    "prefix",
                    "into",
                    "weight_scheme",
                    "buckets",
                    "bin_strategy",
                ],
            );
            if parse_column_list(draft.value("columns").unwrap_or_default()).is_empty() {
                if let Some(col) = default_numeric_column(b).or(prev_col) {
                    draft.set("columns", format_column_list(&[col]));
                }
            }
            if draft.value("order_by").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = default_order_column(b) {
                    draft.set("order_by", (b.quote)(col));
                }
            }
            let no_lags = draft.value("lags").is_none_or(|v| v.trim().is_empty());
            let no_wins = draft.value("windows").is_none_or(|v| v.trim().is_empty());
            if no_lags && no_wins {
                draft.set("lags", "1".to_string());
            }
        }
        "weight_rows" => {
            clear_keys(
                draft,
                &[
                    "columns",
                    "scaler",
                    "suffix",
                    "encoding",
                    "categories",
                    "prefix",
                    "partition_by",
                    "order_by",
                    "lags",
                    "windows",
                    "buckets",
                    "bin_strategy",
                ],
            );
            if draft.value("column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = prev_col.or_else(|| default_any_column(b)) {
                    draft.set("column", col);
                }
            }
        }
        "bin" => {
            clear_keys(
                draft,
                &[
                    "columns",
                    "scaler",
                    "suffix",
                    "encoding",
                    "categories",
                    "prefix",
                    "order_by",
                    "lags",
                    "windows",
                    "weight_scheme",
                ],
            );
            if draft.value("column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = default_numeric_column(b).or(prev_col) {
                    draft.set("column", col);
                }
            }
            if draft.value("buckets").is_none_or(|v| v.trim().is_empty()) {
                draft.set("buckets", "4".to_string());
            }
        }
        _ => {}
    }
}

/// Switch `scaler` in `scale` mode, clearing `partition_by` for `log1p`.
fn set_scaler(draft: &mut Draft, scaler: &str) {
    if scaler == "zscore" {
        draft.set("scaler", String::new());
    } else {
        draft.set("scaler", scaler.to_string());
    }
    if scaler == "log1p" {
        draft.set("partition_by", String::new());
    }
}

/// Switch `encoding` in `encode` mode, clearing `into` on `one_hot` and
/// `categories`/`prefix` on `frequency`.
fn set_encoding(draft: &mut Draft, encoding: &str) {
    draft.set("encoding", encoding.to_string());
    if encoding == "one_hot" {
        draft.set("into", String::new());
    } else {
        draft.set("categories", String::new());
        draft.set("prefix", String::new());
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "build-features-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen, cx.begin);
            changed = true;
        }

        let mode_now = mode_of(draft).to_string();
        match mode_now.as_str() {
            "scale" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NUMERIC COLUMNS");
                let selected = parse_column_list(draft.value("columns").unwrap_or_default());
                if let Some(col) = column_checklist(
                    ui,
                    cx,
                    "build-features-scale-cols",
                    cx.begin.columns,
                    &selected,
                ) {
                    let before = draft.value("columns").unwrap_or_default().to_string();
                    draft.set("columns", toggle_in_pick_order(&before, &col));
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "SCALER");
                let scaler = scaler_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &SCALERS, &scaler) {
                    set_scaler(draft, chosen);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "SUFFIX (OPTIONAL)");
                let suffix_hint = format!("default _{}", scaler_of(draft));
                if let Some(text) = text_field(ui, draft, "suffix", SUFFIX_FIELD, &suffix_hint) {
                    draft.set("suffix", text);
                    changed = true;
                }

                if scaler_of(draft) != "log1p" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "WITHIN GROUPS (OPTIONAL)");
                    if let Some(text) = text_field(
                        ui,
                        draft,
                        "partition_by",
                        PARTITION_BY_FIELD,
                        "optional, e.g. city",
                    ) {
                        draft.set("partition_by", text);
                        changed = true;
                    }
                }
            }
            "encode" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "build-features-encode-col",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "ENCODING");
                let enc = encoding_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &ENCODINGS, &enc) {
                    set_encoding(draft, chosen);
                    changed = true;
                }

                if encoding_of(draft) == "one_hot" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "CATEGORIES");
                    note(ui, cx, "Comma-separated values to turn into 0/1 columns.");
                    if let Some(text) = text_field(
                        ui,
                        draft,
                        "categories",
                        CATEGORIES_FIELD,
                        "e.g. Alameda, Oakland",
                    ) {
                        draft.set("categories", text);
                        changed = true;
                    }
                    ui.add_space(spacing::SPACE_2);
                    caption(ui, cx, "PREFIX (OPTIONAL)");
                    if let Some(text) =
                        text_field(ui, draft, "prefix", PREFIX_FIELD, "blank uses <column>_")
                    {
                        draft.set("prefix", text);
                        changed = true;
                    }
                } else {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "OUTPUT COLUMN (OPTIONAL)");
                    if let Some(text) =
                        text_field(ui, draft, "into", INTO_FIELD, "blank uses <column>_freq")
                    {
                        draft.set("into", text);
                        changed = true;
                    }
                }
            }
            "lag_roll" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NUMERIC COLUMNS");
                let selected = parse_column_list(draft.value("columns").unwrap_or_default());
                if let Some(col) = column_checklist(
                    ui,
                    cx,
                    "build-features-lag-cols",
                    cx.begin.columns,
                    &selected,
                ) {
                    let before = draft.value("columns").unwrap_or_default().to_string();
                    draft.set("columns", toggle_in_pick_order(&before, &col));
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "ORDER BY");
                if let Some(text) =
                    text_field(ui, draft, "order_by", ORDER_BY_FIELD, "e.g. date ASC")
                {
                    draft.set("order_by", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "LAGS (OPTIONAL)");
                if let Some(text) = text_field(ui, draft, "lags", LAGS_FIELD, "e.g. 1, 7") {
                    draft.set("lags", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "PRIOR ROLLING WINDOWS (OPTIONAL)");
                if let Some(text) = text_field(ui, draft, "windows", WINDOWS_FIELD, "e.g. 3, 7") {
                    draft.set("windows", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "WITHIN GROUPS (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "partition_by",
                    PARTITION_BY_FIELD,
                    "optional, e.g. city",
                ) {
                    draft.set("partition_by", text);
                    changed = true;
                }
            }
            "weight_rows" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CLASS COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "build-features-weight-col",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "WEIGHT SCHEME");
                let scheme = weight_scheme_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &WEIGHT_SCHEMES, &scheme) {
                    if chosen == "balanced" {
                        draft.set("weight_scheme", String::new());
                    } else {
                        draft.set("weight_scheme", chosen.to_string());
                    }
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN");
                if let Some(text) =
                    text_field(ui, draft, "into", INTO_FIELD, "default sample_weight")
                {
                    draft.set("into", text);
                    changed = true;
                }
            }
            "bin" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "NUMERIC COLUMN");
                let col_now = draft.value("column").map(str::to_string);
                if let Some(Some(col)) = column_single_select(
                    ui,
                    cx,
                    "build-features-bin-col",
                    cx.begin.columns,
                    col_now.as_deref(),
                    None,
                ) {
                    draft.set("column", col);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "BUCKETS");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "buckets",
                        id: BUCKETS_FIELD,
                        prefix: "",
                        suffix: "bins",
                        hint: "4",
                        bounds: (2, 1_000),
                    },
                ) {
                    draft.set("buckets", next);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "STRATEGY");
                let strat = bin_strategy_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &BIN_STRATEGIES, &strat) {
                    if chosen == "quantile" {
                        draft.set("bin_strategy", String::new());
                    } else {
                        draft.set("bin_strategy", chosen.to_string());
                    }
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "WITHIN GROUPS (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "partition_by",
                    PARTITION_BY_FIELD,
                    "optional, e.g. city",
                ) {
                    draft.set("partition_by", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN (OPTIONAL)");
                if let Some(text) =
                    text_field(ui, draft, "into", INTO_FIELD, "blank uses <column>_bin")
                {
                    draft.set("into", text);
                    changed = true;
                }
            }
            _ => {}
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "build-features",
    verb: "build-features",
    stage: Stage::Model,
    icon: "math-function",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "features",
        from: By::Nothing,
        with_by: false,
    },
};

/// `build-features`' slot.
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
            long_name: "build-features".to_string(),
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
    fn mode_switches_clear_forbidden_arguments_and_seed_defaults() {
        let cols: Vec<String> = ["city", "house_age", "rooms"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "DOUBLE"),
            test_fact("rooms", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("house_age"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        };
        let mut draft = begin(&b).expect("begins");
        assert_eq!(draft.value("columns"), Some("house_age"));

        draft.set("partition_by", "city".to_string());
        set_scaler(&mut draft, "log1p");
        assert_eq!(draft.value("partition_by"), Some(""));

        set_mode(&mut draft, "encode", &b);
        assert_eq!(draft.value("columns"), Some(""));
        assert_eq!(draft.value("scaler"), Some(""));
        assert_eq!(draft.value("column"), Some("house_age"));
        assert_eq!(draft.value("encoding"), Some("frequency"));

        set_encoding(&mut draft, "one_hot");
        draft.set("categories", "Alameda".to_string());
        set_mode(&mut draft, "lag_roll", &b);
        assert_eq!(draft.value("column"), Some(""));
        assert_eq!(draft.value("categories"), Some(""));
        assert_eq!(draft.value("order_by"), Some("city"));
        assert_eq!(draft.value("lags"), Some("1"));

        set_mode(&mut draft, "bin", &b);
        assert_eq!(draft.value("order_by"), Some(""));
        assert_eq!(draft.value("lags"), Some(""));
        assert_eq!(draft.value("buckets"), Some("4"));
        assert_eq!(draft.value("column"), Some("house_age"));

        set_mode(&mut draft, "weight_rows", &b);
        assert_eq!(draft.value("buckets"), Some(""));
        assert_eq!(draft.value("column"), Some("house_age"));
    }

    #[test]
    fn lag_roll_seeds_order_by_from_temporal_column_ahead_of_first_column() {
        let cols: Vec<String> = ["id", "obs_date", "amount"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("obs_date", "DATE"),
            test_fact("amount", "DOUBLE"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let b = Begin {
            start: Start::Cell,
            table: Some("sales"),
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
        set_mode(&mut draft, "lag_roll", &b);
        assert_eq!(draft.value("order_by"), Some("obs_date"));

        // Falls back to a time-like name when no column has temporal storage.
        let text_facts = vec![
            test_fact("id", "BIGINT"),
            test_fact("obs_date", "VARCHAR"),
            test_fact("amount", "DOUBLE"),
        ];
        let b_text = Begin {
            facts: &text_facts,
            ..b
        };
        let mut draft = begin(&b_text).expect("begins with varchar date");
        set_mode(&mut draft, "lag_roll", &b_text);
        assert_eq!(draft.value("order_by"), Some("obs_date"));
    }
}
