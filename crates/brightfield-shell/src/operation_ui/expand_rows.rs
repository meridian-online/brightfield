//! `expand-rows` in the window: unnest a list column, split a delimited text
//! column into rows, or expand a per-row `generate_series` range, asked in the
//! inspector's Operation section.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};

use super::form::{
    caption, choice_row, column_single_select, free_column_name, note, scroll_form, text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// Default delimiter when splitting a text column into rows.
const DEFAULT_SEPARATOR: &str = ",";

/// Default range start / stop for range expansion.
const DEFAULT_RANGE_START: &str = "1";
const DEFAULT_RANGE_STOP: &str = "3";

/// Modes offered by the expand-rows form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExpandMode {
    Split,
    List,
    Range,
}

impl ExpandMode {
    const OPTIONS: [(&'static str, &'static str); 3] = [
        ("split", "delimited text"),
        ("list", "list column"),
        ("range", "range"),
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::List => "list",
            Self::Range => "range",
        }
    }

    fn from_draft(draft: &Draft) -> Self {
        match draft.form_mode {
            Some("split") => return Self::Split,
            Some("list") => return Self::List,
            Some("range") => return Self::Range,
            _ => {}
        }
        let non_empty = |key: &str| draft.value(key).is_some_and(|v| !v.trim().is_empty());
        if non_empty("range_start") || non_empty("range_stop") || non_empty("range_step") {
            Self::Range
        } else if non_empty("separator") {
            Self::Split
        } else {
            Self::List
        }
    }
}

/// Whether `storage` names a DuckDB list or array column type.
fn is_list_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    upper.ends_with("[]") || upper.starts_with("LIST") || upper.starts_with("ARRAY")
}

/// Whether `storage` names a DuckDB string column type.
fn is_text_storage(storage: &str) -> bool {
    let upper = storage.trim().to_ascii_uppercase();
    matches!(upper.as_str(), "VARCHAR" | "TEXT" | "STRING")
}

fn storage_of<'a>(b: &'a Begin<'_>, column: &str) -> Option<&'a str> {
    b.facts
        .iter()
        .find(|f| f.column.eq_ignore_ascii_case(column))
        .map(|f| f.storage.as_str())
}

fn switch_mode(draft: &mut Draft, to: &str, b: &Begin<'_>) {
    let prev_mode = ExpandMode::from_draft(draft);
    let default_col = || {
        b.column
            .or_else(|| b.columns.first().map(String::as_str))
            .map(str::to_string)
    };
    match to {
        "split" => {
            draft.form_mode = Some("split");
            if draft.value("column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = default_col() {
                    draft.set("column", col);
                }
            }
            if draft.value("separator").is_none_or(|v| v.trim().is_empty()) {
                draft.set("separator", DEFAULT_SEPARATOR.to_string());
            }
            draft.set("range_start", String::new());
            draft.set("range_stop", String::new());
            draft.set("range_step", String::new());
            if prev_mode == ExpandMode::Range
                && draft.value("into") == Some(free_column_name("n", b.columns).as_str())
            {
                draft.set("into", String::new());
            }
        }
        "list" => {
            draft.form_mode = Some("list");
            if draft.value("column").is_none_or(|v| v.trim().is_empty()) {
                if let Some(col) = default_col() {
                    draft.set("column", col);
                }
            }
            draft.set("separator", String::new());
            draft.set("range_start", String::new());
            draft.set("range_stop", String::new());
            draft.set("range_step", String::new());
            if prev_mode == ExpandMode::Range
                && draft.value("into") == Some(free_column_name("n", b.columns).as_str())
            {
                draft.set("into", String::new());
            }
        }
        "range" => {
            draft.form_mode = Some("range");
            draft.set("column", String::new());
            draft.set("separator", String::new());
            if draft
                .value("range_start")
                .is_none_or(|v| v.trim().is_empty())
            {
                draft.set("range_start", DEFAULT_RANGE_START.to_string());
            }
            if draft
                .value("range_stop")
                .is_none_or(|v| v.trim().is_empty())
            {
                draft.set("range_stop", DEFAULT_RANGE_STOP.to_string());
            }
            if draft.value("into").is_none_or(|v| v.trim().is_empty()) {
                draft.set("into", free_column_name("n", b.columns));
            }
        }
        _ => {}
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("expand-rows")))?;
    let mut draft = Draft::empty("expand-rows");
    draft.on = Some(table.to_string());
    if let Some(col) = b.column.or_else(|| b.columns.first().map(String::as_str)) {
        match storage_of(b, col) {
            Some(storage) if is_list_storage(storage) => {
                draft.form_mode = Some("list");
                draft.set("column", col.to_string());
            }
            Some(storage) if is_text_storage(storage) => {
                draft.form_mode = Some("split");
                draft.set("column", col.to_string());
                draft.set("separator", DEFAULT_SEPARATOR.to_string());
            }
            None => {
                // Without column facts (e.g. step preview), split delimited text on the column.
                draft.form_mode = Some("split");
                draft.set("column", col.to_string());
                draft.set("separator", DEFAULT_SEPARATOR.to_string());
            }
            Some(_) => {
                // Non-list, non-text columns (e.g. numbers) open in range mode so preview stays live.
                draft.form_mode = Some("range");
                draft.set("range_start", DEFAULT_RANGE_START.to_string());
                draft.set("range_stop", DEFAULT_RANGE_STOP.to_string());
                draft.set("into", free_column_name("n", b.columns));
            }
        }
    } else {
        draft.form_mode = Some("range");
        draft.set("range_start", DEFAULT_RANGE_START.to_string());
        draft.set("range_stop", DEFAULT_RANGE_STOP.to_string());
        draft.set("into", free_column_name("n", b.columns));
    }
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);

    scroll_form(ui, "expand-rows-form", |ui| {
        let mode = ExpandMode::from_draft(draft);

        ui.add_space(spacing::SPACE_3);
        caption(ui, cx, "EXPAND FROM");
        if let Some(chosen) = choice_row(ui, &ExpandMode::OPTIONS, mode.as_str()) {
            switch_mode(draft, chosen, cx.begin);
            changed = true;
        }

        let mode = ExpandMode::from_draft(draft);
        ui.add_space(spacing::SPACE_3);
        match mode {
            ExpandMode::Split | ExpandMode::List => {
                caption(ui, cx, "COLUMN");
                let current = draft.value("column").filter(|v| !v.trim().is_empty());
                if let Some(Some(picked)) = column_single_select(
                    ui,
                    cx,
                    "expand-rows-column",
                    cx.begin.columns,
                    current,
                    None,
                ) {
                    draft.set("column", picked);
                    changed = true;
                }
                if mode == ExpandMode::Split {
                    ui.add_space(spacing::SPACE_2);
                    caption(ui, cx, "SEPARATOR");
                    if let Some(text) =
                        text_field(ui, draft, "separator", "expand-rows-separator", ", or |")
                    {
                        draft.set("separator", text);
                        changed = true;
                    }
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "INTO NEW COLUMN (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "into",
                    "expand-rows-into",
                    "leave blank to replace in place",
                ) {
                    draft.set("into", text);
                    changed = true;
                }
            }
            ExpandMode::Range => {
                caption(ui, cx, "START EXPRESSION");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "range_start",
                    "expand-rows-range-start",
                    "1 or start_date",
                ) {
                    draft.set("range_start", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "STOP EXPRESSION (INCLUSIVE)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "range_stop",
                    "expand-rows-range-stop",
                    "3, copies, or end_date",
                ) {
                    draft.set("range_stop", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "STEP EXPRESSION (OPTIONAL)");
                if let Some(text) = text_field(
                    ui,
                    draft,
                    "range_step",
                    "expand-rows-range-step",
                    "1 or INTERVAL 1 DAY",
                ) {
                    draft.set("range_step", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
                caption(ui, cx, "INTO NEW COLUMN");
                if let Some(text) = text_field(ui, draft, "into", "expand-rows-into", "n") {
                    draft.set("into", text);
                    changed = true;
                }
                ui.add_space(spacing::SPACE_1);
                note(ui, cx, "Uses DuckDB generate_series(start, stop[, step]).");
            }
        }

        ui.add_space(spacing::SPACE_3);
        let mut keep_empty = draft.value("keep_empty") == Some("true");
        let check = ui.checkbox(
            &mut keep_empty,
            egui::RichText::new("Keep empty or null rows")
                .font(ui_font())
                .color(primary),
        );
        if check.changed() {
            draft.set(
                "keep_empty",
                if keep_empty {
                    "true".to_string()
                } else {
                    String::new()
                },
            );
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
    long_name: "expand-rows",
    verb: "expand-rows",
    stage: Stage::Shape,
    icon: "list-details",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "expanded",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `expand-rows`'s slot.
#[must_use]
pub fn ui() -> Option<&'static OperationUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperationDescription;
    use crate::operation_ui::form::test_fact;
    use brightfield_protocol::silver::FinetypeTransforms;

    fn empty_desc() -> OperationDescription {
        OperationDescription {
            long_name: "expand-rows".to_string(),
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
    fn begin_picks_mode_from_column_storage_type() {
        let cols = vec![
            "tags".to_string(),
            "city".to_string(),
            "house_age".to_string(),
        ];
        let facts = vec![
            test_fact("tags", "VARCHAR[]"),
            test_fact("city", "VARCHAR"),
            test_fact("house_age", "BIGINT"),
        ];
        let desc = empty_desc();
        let transforms = FinetypeTransforms::vendored();
        let quote = |name: &str| name.to_string();
        let make = |col: &'static str| Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some(col),
            columns: &cols,
            facts: &facts,
            description: &desc,
            taken: &[],
            model: None,
            transforms: &transforms,
            quote: &quote,
        };

        let list = begin(&make("tags")).expect("list draft");
        assert_eq!(ExpandMode::from_draft(&list), ExpandMode::List);
        assert_eq!(list.value("column"), Some("tags"));
        assert_eq!(list.value("separator"), None);

        let split = begin(&make("city")).expect("split draft");
        assert_eq!(ExpandMode::from_draft(&split), ExpandMode::Split);
        assert_eq!(split.value("column"), Some("city"));
        assert_eq!(split.value("separator"), Some(","));

        let mut range = begin(&make("house_age")).expect("range draft");
        assert_eq!(ExpandMode::from_draft(&range), ExpandMode::Range);
        assert_eq!(range.value("range_start"), Some("1"));
        assert_eq!(range.value("range_stop"), Some("3"));
        assert_eq!(range.value("into"), Some("n"));

        // Switching from range back to split clears range arguments and default `n`.
        switch_mode(&mut range, "split", &make("city"));
        assert_eq!(ExpandMode::from_draft(&range), ExpandMode::Split);
        assert_eq!(range.value("column"), Some("city"));
        assert_eq!(range.value("separator"), Some(","));
        assert_eq!(range.value("range_start"), Some(""));
        assert_eq!(range.value("into"), Some(""));

        // Clearing separator mid-edit keeps Split mode so the SEPARATOR box stays visible.
        range.set("separator", String::new());
        assert_eq!(ExpandMode::from_draft(&range), ExpandMode::Split);

        // Clearing range bounds mid-edit keeps Range mode.
        switch_mode(&mut range, "range", &make("house_age"));
        range.set("range_start", String::new());
        range.set("range_stop", String::new());
        assert_eq!(ExpandMode::from_draft(&range), ExpandMode::Range);
    }
}
