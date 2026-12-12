//! `resample-series` in the window: transform a time series by bucketing into
//! regular intervals, filling gaps on a regular spine, differencing or
//! smoothing, decomposing into trend/season/remainder, or computing
//! autocorrelation, asked in a form in the inspector's Operation section.
//!
//! It starts from `t` on a cell, from "Resample a time series" on a column
//! header's menu, from the Model ribbon tab, or from the palette. When the
//! chosen `time_column` is temporal (`DATE` / `TIMESTAMP*`), it opens in
//! `bucket` mode (`interval = "1 day"`); otherwise it opens in `difference`
//! mode so the preview runs live on ordered non-temporal tables too. Mode and
//! transform switches clear every forbidden parameter, and Enter keeps the
//! step (`<table>_resampled_<value>`).

use meridian_design::spacing;

use super::form::{
    caption, choice_row, column_checklist, column_single_select, is_numeric_column,
    is_temporal_column, parse_column_list, remove_from_list, scroll_form, stepped_int_field,
    text_field, toggle_in_table_order, SteppedIntField,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};

const MODES: [(&str, &str); 5] = [
    ("bucket", "bucket"),
    ("fill_gaps", "fill gaps"),
    ("difference", "difference"),
    ("decompose", "decompose"),
    ("autocorrelation", "ACF"),
];

const AGGREGATES: [(&str, &str); 7] = [
    ("sum", "sum"),
    ("avg", "avg"),
    ("min", "min"),
    ("max", "max"),
    ("count", "count"),
    ("first", "first"),
    ("last", "last"),
];

const BUCKET_FILLS: [(&str, &str); 6] = [
    ("none", "none"),
    ("null", "null"),
    ("zero", "zero"),
    ("ffill", "ffill"),
    ("bfill", "bfill"),
    ("linear", "linear"),
];

const GAP_FILLS: [(&str, &str); 5] = [
    ("null", "null"),
    ("zero", "zero"),
    ("ffill", "ffill"),
    ("bfill", "bfill"),
    ("linear", "linear"),
];

const TRANSFORMS: [(&str, &str); 4] = [
    ("diff", "diff"),
    ("pct_change", "pct change"),
    ("cumsum", "cumsum"),
    ("rolling_avg", "rolling avg"),
];

/// The id of the form's `interval` text field.
pub const INTERVAL_FIELD: &str = "resample-series-interval";

/// The id of the form's `inserted_column` text field.
pub const INSERTED_COLUMN_FIELD: &str = "resample-series-inserted-column";

/// The id of the form's `lag` stepped integer field.
pub const LAG_FIELD: &str = "resample-series-lag";

/// The id of the form's `window` stepped integer field.
pub const WINDOW_FIELD: &str = "resample-series-window";

/// The id of the form's `into` text field.
pub const INTO_FIELD: &str = "resample-series-into";

/// The id of the form's `period` stepped integer field.
pub const PERIOD_FIELD: &str = "resample-series-period";

/// The id of the form's `max_lag` stepped integer field.
pub const MAX_LAG_FIELD: &str = "resample-series-max-lag";

fn looks_like_time(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("date")
        || lower.contains("time")
        || lower.ends_with("_ts")
        || lower == "ts"
        || lower.contains("day")
        || lower.contains("period")
        || lower.contains("month")
        || lower.contains("year")
}

fn has_datetime_label(b: &Begin<'_>, column: &str) -> bool {
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .is_some_and(|f| {
            f.label
                .as_deref()
                .is_some_and(|label| label.starts_with("datetime."))
        })
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b.table.ok_or_else(|| {
        format!(
            "{} needs a table in front.",
            super::title("resample-series")
        )
    })?;
    if b.columns.len() < 2 {
        return Err(format!(
            "{} needs at least two columns.",
            super::title("resample-series")
        ));
    }
    // Prefer a genuine DuckDB DATE/TIMESTAMP storage column for `bucket` mode;
    // FineType `datetime.*` labels (such as `datetime.component.year` BIGINT or
    // VARCHAR date text) and time-like names act as fallback hints for
    // `time_column` in `difference` mode
    // (`datetime_label_on_non_temporal_storage_does_not_open_bucket_mode`).
    let temporal_col = b.columns.iter().find(|c| is_temporal_column(b, c)).cloned();
    let time_col = temporal_col
        .clone()
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| has_datetime_label(b, c) || looks_like_time(c))
                .cloned()
        })
        .unwrap_or_else(|| b.columns[0].clone());
    let value_col = b
        .column
        .and_then(|cur| {
            b.columns.iter().find(|c| {
                c.eq_ignore_ascii_case(cur)
                    && !c.eq_ignore_ascii_case(&time_col)
                    && (b.facts.is_empty() || is_numeric_column(b, c))
            })
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(&time_col) && is_numeric_column(b, c))
        })
        .or_else(|| {
            b.columns
                .iter()
                .find(|c| !c.eq_ignore_ascii_case(&time_col))
        })
        .cloned()
        .unwrap_or_else(|| b.columns[1].clone());

    let mut draft = Draft::empty("resample-series");
    draft.on = Some(table.to_string());
    draft.set("time_column", time_col);
    draft.set("value_column", value_col);
    if temporal_col.is_some() {
        draft.set("interval", "1 day".to_string());
    } else {
        // Non-temporal storage opens in `difference` so preview starts live.
        draft.set("mode", "difference".to_string());
    }
    Ok(draft)
}

fn mode_of(draft: &Draft) -> &str {
    draft
        .value("mode")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("bucket")
}

fn aggregate_of(draft: &Draft) -> &str {
    draft
        .value("aggregate")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("sum")
}

fn fill_of<'a>(draft: &'a Draft, default: &'a str) -> &'a str {
    draft
        .value("fill")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(default)
}

fn transform_of(draft: &Draft) -> &str {
    draft
        .value("transform")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("diff")
}

fn clear_keys(draft: &mut Draft, keys: &[&'static str]) {
    for &key in keys {
        draft.set(key, String::new());
    }
}

/// Switch `mode`, clearing every mode-forbidden key and seeding required
/// parameters (`mode_and_transform_switches_clear_forbidden_arguments`).
fn set_mode(draft: &mut Draft, mode: &str) {
    if mode == "bucket" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    match mode {
        "bucket" => {
            clear_keys(
                draft,
                &[
                    "inserted_column",
                    "transform",
                    "lag",
                    "window",
                    "into",
                    "period",
                    "max_lag",
                ],
            );
            if draft.value("interval").is_none_or(|v| v.trim().is_empty()) {
                draft.set("interval", "1 day".to_string());
            }
        }
        "fill_gaps" => {
            clear_keys(
                draft,
                &[
                    "aggregate",
                    "transform",
                    "lag",
                    "window",
                    "into",
                    "period",
                    "max_lag",
                ],
            );
            if draft.value("interval").is_none_or(|v| v.trim().is_empty()) {
                draft.set("interval", "1 day".to_string());
            }
            if draft.value("fill").map(str::trim) == Some("none") {
                draft.set("fill", String::new());
            }
        }
        "difference" => {
            clear_keys(
                draft,
                &[
                    "interval",
                    "aggregate",
                    "fill",
                    "inserted_column",
                    "period",
                    "max_lag",
                ],
            );
        }
        "decompose" => {
            clear_keys(
                draft,
                &[
                    "interval",
                    "aggregate",
                    "fill",
                    "inserted_column",
                    "transform",
                    "lag",
                    "window",
                    "into",
                    "max_lag",
                ],
            );
            if draft.value("period").is_none_or(|v| v.trim().is_empty()) {
                draft.set("period", "4".to_string());
            }
        }
        "autocorrelation" => {
            clear_keys(
                draft,
                &[
                    "interval",
                    "aggregate",
                    "fill",
                    "inserted_column",
                    "transform",
                    "lag",
                    "window",
                    "into",
                    "period",
                ],
            );
        }
        _ => {}
    }
}

/// Switch `transform` in `difference` mode, clearing `lag` or `window` where
/// arc forbids them (`mode_and_transform_switches_clear_forbidden_arguments`).
fn set_transform(draft: &mut Draft, transform: &str) {
    if transform == "diff" {
        draft.set("transform", String::new());
    } else {
        draft.set("transform", transform.to_string());
    }
    match transform {
        "rolling_avg" => draft.set("lag", String::new()),
        "cumsum" => {
            draft.set("lag", String::new());
            draft.set("window", String::new());
        }
        _ => draft.set("window", String::new()),
    }
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "resample-series-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = mode_of(draft).to_string();
        if let Some(chosen) = choice_row(ui, &MODES, &mode) {
            set_mode(draft, chosen);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TIME COLUMN");
        let time_now = draft.value("time_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "resample-series-time",
            cx.begin.columns,
            time_now.as_deref(),
            None,
        ) {
            let prev = time_now.unwrap_or_default();
            if draft
                .value("value_column")
                .is_some_and(|v| v.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("value_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("time_column", col);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "VALUE COLUMN");
        let val_now = draft.value("value_column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "resample-series-value",
            cx.begin.columns,
            val_now.as_deref(),
            None,
        ) {
            let prev = val_now.unwrap_or_default();
            if draft
                .value("time_column")
                .is_some_and(|t| t.eq_ignore_ascii_case(&col))
                && !prev.is_empty()
            {
                draft.set("time_column", prev);
            }
            let groups = draft.value("group_by").unwrap_or_default().to_string();
            draft.set("group_by", remove_from_list(&groups, &col));
            draft.set("value_column", col);
            changed = true;
        }

        let mode_now = mode_of(draft).to_string();
        match mode_now.as_str() {
            "bucket" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "INTERVAL");
                if let Some(text) =
                    text_field(ui, draft, "interval", INTERVAL_FIELD, "e.g. 1 day, 1 hour")
                {
                    draft.set("interval", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "AGGREGATE");
                let agg = aggregate_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &AGGREGATES, &agg) {
                    if chosen == "sum" {
                        draft.set("aggregate", String::new());
                    } else {
                        draft.set("aggregate", chosen.to_string());
                    }
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "MISSING BUCKETS");
                let fill = fill_of(draft, "none").to_string();
                if let Some(chosen) = choice_row(ui, &BUCKET_FILLS, &fill) {
                    if chosen == "none" {
                        draft.set("fill", String::new());
                    } else {
                        draft.set("fill", chosen.to_string());
                    }
                    changed = true;
                }
            }
            "fill_gaps" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "INTERVAL");
                if let Some(text) =
                    text_field(ui, draft, "interval", INTERVAL_FIELD, "e.g. 1 day, 1 hour")
                {
                    draft.set("interval", text);
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "FILL STRATEGY");
                let fill = fill_of(draft, "null").to_string();
                if let Some(chosen) = choice_row(ui, &GAP_FILLS, &fill) {
                    if chosen == "null" {
                        draft.set("fill", String::new());
                    } else {
                        draft.set("fill", chosen.to_string());
                    }
                    changed = true;
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "INSERTED FLAG COLUMN (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "inserted_column",
                    INSERTED_COLUMN_FIELD,
                    "optional, e.g. is_inserted",
                ) {
                    draft.set("inserted_column", text);
                    changed = true;
                }
            }
            "difference" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "TRANSFORM");
                let transform = transform_of(draft).to_string();
                if let Some(chosen) = choice_row(ui, &TRANSFORMS, &transform) {
                    set_transform(draft, chosen);
                    changed = true;
                }

                let transform_now = transform_of(draft).to_string();
                if matches!(transform_now.as_str(), "diff" | "pct_change") {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "LAG");
                    if let Some(next) = stepped_int_field(
                        ui,
                        cx,
                        draft,
                        &SteppedIntField {
                            key: "lag",
                            id: LAG_FIELD,
                            prefix: "",
                            suffix: "rows",
                            hint: "1",
                            bounds: (1, 10_000),
                        },
                    ) {
                        draft.set("lag", next);
                        changed = true;
                    }
                } else if transform_now == "rolling_avg" {
                    ui.add_space(spacing::SPACE_4);
                    caption(ui, cx, "WINDOW");
                    if let Some(next) = stepped_int_field(
                        ui,
                        cx,
                        draft,
                        &SteppedIntField {
                            key: "window",
                            id: WINDOW_FIELD,
                            prefix: "",
                            suffix: "rows",
                            hint: "3",
                            bounds: (2, 10_000),
                        },
                    ) {
                        draft.set("window", next);
                        changed = true;
                    }
                }

                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "OUTPUT COLUMN");
                if let Some(text) = text_field(ui, draft, "into", INTO_FIELD, "default transformed")
                {
                    draft.set("into", text);
                    changed = true;
                }
            }
            "decompose" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "SEASONAL PERIOD");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "period",
                        id: PERIOD_FIELD,
                        prefix: "",
                        suffix: "periods",
                        hint: "4",
                        bounds: (2, 10_000),
                    },
                ) {
                    draft.set("period", next);
                    changed = true;
                }
            }
            "autocorrelation" => {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "MAX LAG");
                if let Some(next) = stepped_int_field(
                    ui,
                    cx,
                    draft,
                    &SteppedIntField {
                        key: "max_lag",
                        id: MAX_LAG_FIELD,
                        prefix: "",
                        suffix: "lags",
                        hint: "10",
                        bounds: (1, 1_000),
                    },
                ) {
                    draft.set("max_lag", next);
                    changed = true;
                }
            }
            _ => {}
        }

        let time_col = draft.value("time_column").unwrap_or_default().to_string();
        let val_col = draft.value("value_column").unwrap_or_default().to_string();
        let available: Vec<String> = cx
            .begin
            .columns
            .iter()
            .filter(|c| !c.eq_ignore_ascii_case(&time_col) && !c.eq_ignore_ascii_case(&val_col))
            .cloned()
            .collect();
        if !available.is_empty() {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "SERIES GROUP BY (OPTIONAL)");
            let selected = parse_column_list(draft.value("group_by").unwrap_or_default());
            if let Some(col) =
                column_checklist(ui, cx, "resample-series-group-by", &available, &selected)
            {
                let before = draft.value("group_by").unwrap_or_default().to_string();
                draft.set(
                    "group_by",
                    toggle_in_table_order(&before, &col, cx.begin.columns),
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
    long_name: "resample-series",
    verb: "resample-series",
    stage: Stage::Model,
    icon: "transform",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "resampled",
        from: By::Name("value_column"),
        with_by: false,
    },
};

/// `resample-series`' slot.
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
            long_name: "resample-series".to_string(),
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
    fn mode_and_transform_switches_clear_forbidden_arguments() {
        let cols: Vec<String> = ["obs_date", "revenue", "region"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts = vec![
            test_fact("obs_date", "DATE"),
            test_fact("revenue", "DOUBLE"),
            test_fact("region", "VARCHAR"),
        ];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("sales"),
            column: Some("revenue"),
            columns: &cols,
            facts: &facts,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("time_column"), Some("obs_date"));
        assert_eq!(draft.value("value_column"), Some("revenue"));
        assert_eq!(draft.value("interval"), Some("1 day"));
        assert_eq!(draft.value("mode"), None);

        draft.set("aggregate", "avg".to_string());
        draft.set("fill", "none".to_string());
        set_mode(&mut draft, "fill_gaps");
        assert_eq!(draft.value("aggregate"), Some(""));
        assert_eq!(draft.value("fill"), Some(""));
        assert_eq!(draft.value("interval"), Some("1 day"));

        set_mode(&mut draft, "difference");
        assert_eq!(draft.value("interval"), Some(""));
        draft.set("lag", "2".to_string());
        set_transform(&mut draft, "rolling_avg");
        assert_eq!(draft.value("lag"), Some(""));
        draft.set("window", "5".to_string());
        set_transform(&mut draft, "cumsum");
        assert_eq!(draft.value("window"), Some(""));

        set_mode(&mut draft, "decompose");
        assert_eq!(draft.value("transform"), Some(""));
        assert_eq!(draft.value("period"), Some("4"));

        set_mode(&mut draft, "autocorrelation");
        assert_eq!(draft.value("period"), Some(""));
    }

    #[test]
    fn datetime_label_on_non_temporal_storage_does_not_open_bucket_mode() {
        let mut year_fact = test_fact("year", "BIGINT");
        year_fact.label = Some("datetime.component.year".to_string());
        let d = desc();
        let q = |s: &str| s.to_string();

        // A BIGINT `year` labelled `datetime.component.year` placed ahead of a
        // real DATE column does not prevent picking the DATE column for bucket.
        let cols_with_date: Vec<String> = ["year", "obs_date", "revenue"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts_with_date = vec![
            year_fact.clone(),
            test_fact("obs_date", "DATE"),
            test_fact("revenue", "DOUBLE"),
        ];
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("sales"),
            column: Some("revenue"),
            columns: &cols_with_date,
            facts: &facts_with_date,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins with date");
        assert_eq!(draft.value("time_column"), Some("obs_date"));
        assert_eq!(draft.value("mode"), None);
        assert_eq!(draft.value("interval"), Some("1 day"));

        // Without a DATE/TIMESTAMP column, a BIGINT `year` labelled
        // `datetime.component.year` is picked as `time_column` and the form
        // opens in `difference` mode.
        let cols_no_date: Vec<String> = ["year", "revenue"]
            .iter()
            .map(|c| (*c).to_string())
            .collect();
        let facts_no_date = vec![year_fact, test_fact("revenue", "DOUBLE")];
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("sales"),
            column: Some("revenue"),
            columns: &cols_no_date,
            facts: &facts_no_date,
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins without date");
        assert_eq!(draft.value("time_column"), Some("year"));
        assert_eq!(draft.value("mode"), Some("difference"));
        assert_eq!(draft.value("interval"), None);
    }
}
