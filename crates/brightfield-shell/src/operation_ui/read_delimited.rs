//! `read-delimited` in the window: read a delimited or fixed-width text file
//! with explicit dialect options or 1-based character slices, asked in a form
//! in the inspector's Operation section.
//!
//! It starts from `ctrl-r` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. Local non-glob files preview live in
//! the grid on a fresh bounded connection; URLs, globs, and `~` paths are
//! validated through arc and run on `Run`.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{
    caption, choice_row, free_column_name, note, scroll_form, stepped_int_field, text_field,
    SteppedIntField,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::protocol::ui_font;

/// Maximum height of the scrollable column/field list so controls below stay
/// in reach at narrow viewports.
const SCHEMA_LIST_MAX_HEIGHT: f32 = 180.0;

const MODES: [(&str, &str); 2] = [("delimited", "delimited"), ("fixed_width", "fixed width")];

const DELIMITER_PRESETS: [(&str, &str); 5] = [
    ("", "auto"),
    (",", ","),
    (";", ";"),
    ("|", "|"),
    ("\t", "tab"),
];

const HEADER_OPTIONS: [(&str, &str); 3] = [("", "auto"), ("true", "yes"), ("false", "no")];

const ALL_VARCHAR_OPTIONS: [(&str, &str); 2] = [("false", "infer types"), ("true", "all VARCHAR")];

const NULL_PADDING_OPTIONS: [(&str, &str); 2] =
    [("false", "strict width"), ("true", "pad short rows")];

const IGNORE_ERRORS_OPTIONS: [(&str, &str); 2] =
    [("false", "fail on bad rows"), ("true", "skip bad rows")];

const TRIM_OPTIONS: [(&str, &str); 2] = [("true", "trim"), ("false", "keep spaces")];

const DELIMITED_ONLY_KEYS: [&str; 9] = [
    "delimiter",
    "header",
    "quote",
    "escape",
    "null_values",
    "all_varchar",
    "null_padding",
    "ignore_errors",
    "columns",
];

/// One explicit output column entry in `read-delimited`'s `columns` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ColumnEntry {
    name: String,
    #[serde(rename = "type")]
    ty: String,
}

/// One 1-based slice entry in `read-delimited`'s `fields` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FieldEntry {
    name: String,
    start: i64,
    width: i64,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    ty: Option<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    trim: bool,
}

const fn default_true() -> bool {
    true
}

const fn is_true(value: &bool) -> bool {
    *value
}

fn parse_columns(text: &str) -> Vec<ColumnEntry> {
    serde_json::from_str::<Vec<ColumnEntry>>(text).unwrap_or_default()
}

fn format_columns(entries: &[ColumnEntry]) -> String {
    if entries.is_empty() {
        String::new()
    } else {
        serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
    }
}

fn parse_fields(text: &str) -> Vec<FieldEntry> {
    serde_json::from_str::<Vec<FieldEntry>>(text).unwrap_or_default()
}

fn format_fields(entries: &[FieldEntry]) -> String {
    serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
}

fn starter_fields() -> Vec<FieldEntry> {
    vec![FieldEntry {
        name: "col_1".to_string(),
        start: 1,
        width: 10,
        ty: None,
        trim: true,
    }]
}

fn switch_mode(draft: &mut Draft, next: &'static str) {
    if next == "fixed_width" {
        draft.set("mode", "fixed_width".to_string());
        for key in DELIMITED_ONLY_KEYS {
            draft.set(key, String::new());
        }
        if parse_fields(draft.value("fields").unwrap_or_default()).is_empty() {
            draft.set("fields", format_fields(&starter_fields()));
        }
    } else {
        draft.set("mode", String::new());
        draft.set("fields", String::new());
    }
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    Ok(Draft::empty("read-delimited"))
}

fn draw_delimited_options(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "DELIMITER");
    let current_delim = draft.value("delimiter").unwrap_or_default();
    if let Some(preset) = choice_row(ui, &DELIMITER_PRESETS, current_delim) {
        draft.set("delimiter", preset.to_string());
        changed = true;
    }
    let current_delim = draft.value("delimiter").unwrap_or_default();
    let mut custom_delim = if current_delim == "\t" {
        "\\t".to_string()
    } else {
        current_delim.to_string()
    };
    if ui
        .add(
            egui::TextEdit::singleline(&mut custom_delim)
                .id(egui::Id::new("read-delimited-delimiter"))
                .font(font.clone())
                .hint_text("auto-detect (or type , ; | \\t)")
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        let stored = if custom_delim == "\\t" {
            "\t".to_string()
        } else {
            custom_delim
        };
        draft.set("delimiter", stored);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "HEADER ROW");
    let header = draft.value("header").map(str::trim).unwrap_or_default();
    if let Some(choice) = choice_row(ui, &HEADER_OPTIONS, header) {
        draft.set("header", choice.to_string());
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "QUOTING AND NULLS");
    ui.horizontal(|ui| {
        let mut quote = draft.value("quote").unwrap_or_default().to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut quote)
                    .id(egui::Id::new("read-delimited-quote"))
                    .font(font.clone())
                    .hint_text("quote (auto)")
                    .desired_width(92.0),
            )
            .changed()
        {
            draft.set("quote", quote);
            changed = true;
        }
        let mut escape = draft.value("escape").unwrap_or_default().to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut escape)
                    .id(egui::Id::new("read-delimited-escape"))
                    .font(font.clone())
                    .hint_text("escape (auto)")
                    .desired_width(92.0),
            )
            .changed()
        {
            draft.set("escape", escape);
            changed = true;
        }
    });
    if let Some(next) = text_field(
        ui,
        draft,
        "null_values",
        "read-delimited-null-values",
        "null strings (e.g. NA, NULL, -)",
    ) {
        draft.set("null_values", next);
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "TYPES AND MALFORMED ROWS");
    let all_varchar = match draft.value("all_varchar").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &ALL_VARCHAR_OPTIONS, all_varchar) {
        if choice == "true" {
            draft.set("all_varchar", "true".to_string());
            draft.set("columns", String::new());
        } else {
            draft.set("all_varchar", String::new());
        }
        changed = true;
    }

    let null_padding = match draft.value("null_padding").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &NULL_PADDING_OPTIONS, null_padding) {
        draft.set(
            "null_padding",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }

    let ignore_errors = match draft.value("ignore_errors").map(str::trim) {
        Some("true") => "true",
        _ => "false",
    };
    if let Some(choice) = choice_row(ui, &IGNORE_ERRORS_OPTIONS, ignore_errors) {
        draft.set(
            "ignore_errors",
            if choice == "true" {
                "true".to_string()
            } else {
                String::new()
            },
        );
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "EXPLICIT COLUMNS (OPTIONAL)");
    let mut columns = parse_columns(draft.value("columns").unwrap_or_default());
    let mut cols_changed = false;
    let mut remove_at = None;
    if !columns.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("read-delimited-columns")
            .max_height(SCHEMA_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, col) in columns.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        let mut name = col.name.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut name)
                                    .id(egui::Id::new(format!("read-delimited-col-name-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("name")
                                    .desired_width(96.0),
                            )
                            .changed()
                        {
                            col.name = name;
                            cols_changed = true;
                        }
                        let mut ty = col.ty.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut ty)
                                    .id(egui::Id::new(format!("read-delimited-col-type-{idx}")))
                                    .font(font.clone())
                                    .hint_text("VARCHAR")
                                    .desired_width(80.0),
                            )
                            .changed()
                        {
                            col.ty = ty;
                            cols_changed = true;
                        }
                        if ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                        {
                            remove_at = Some(idx);
                        }
                    });
                }
            });
    }
    if let Some(idx) = remove_at {
        columns.remove(idx);
        cols_changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font))
        .clicked()
    {
        let existing: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        columns.push(ColumnEntry {
            name: free_column_name("col", &existing),
            ty: "VARCHAR".to_string(),
        });
        draft.set("all_varchar", String::new());
        cols_changed = true;
    }
    if cols_changed {
        draft.set("columns", format_columns(&columns));
        changed = true;
    }

    changed
}

fn draw_fixed_width_fields(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "FIXED-WIDTH FIELDS (1-BASED)");
    let mut fields = parse_fields(draft.value("fields").unwrap_or_default());
    if fields.is_empty() {
        fields = starter_fields();
        changed = true;
    }
    let mut remove_at = None;
    let count = fields.len();
    egui::ScrollArea::vertical()
        .id_salt("read-delimited-fields")
        .max_height(SCHEMA_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, field) in fields.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("#{}", idx + 1))
                            .font(font.clone())
                            .color(muted),
                    );
                    let mut name = field.name.clone();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut name)
                                .id(egui::Id::new(format!("read-delimited-field-name-{idx}")))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("column name")
                                .desired_width(116.0),
                        )
                        .changed()
                    {
                        field.name = name;
                        changed = true;
                    }
                    if count > 1
                        && ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                    {
                        remove_at = Some(idx);
                    }
                });
                ui.horizontal(|ui| {
                    let start_id = egui::Id::new(format!("read-delimited-field-start-{idx}"));
                    let mut start_text = if ui.memory(|m| m.has_focus(start_id)) {
                        ui.data(|d| {
                            d.get_temp::<String>(start_id)
                                .unwrap_or_else(|| field.start.to_string())
                        })
                    } else {
                        ui.data_mut(|d| d.remove_temp::<String>(start_id));
                        field.start.to_string()
                    };
                    let start_resp = ui.add(
                        egui::TextEdit::singleline(&mut start_text)
                            .id(start_id)
                            .font(font.clone())
                            .hint_text("start")
                            .desired_width(48.0),
                    );
                    if start_resp.changed() {
                        ui.data_mut(|d| d.insert_temp(start_id, start_text.clone()));
                        if let Ok(parsed) = start_text.trim().parse::<i64>() {
                            if parsed >= 1 && parsed != field.start {
                                field.start = parsed;
                                changed = true;
                            }
                        }
                    } else if !start_resp.has_focus() {
                        ui.data_mut(|d| d.remove_temp::<String>(start_id));
                    }

                    let width_id = egui::Id::new(format!("read-delimited-field-width-{idx}"));
                    let mut width_text = if ui.memory(|m| m.has_focus(width_id)) {
                        ui.data(|d| {
                            d.get_temp::<String>(width_id)
                                .unwrap_or_else(|| field.width.to_string())
                        })
                    } else {
                        ui.data_mut(|d| d.remove_temp::<String>(width_id));
                        field.width.to_string()
                    };
                    let width_resp = ui.add(
                        egui::TextEdit::singleline(&mut width_text)
                            .id(width_id)
                            .font(font.clone())
                            .hint_text("width")
                            .desired_width(48.0),
                    );
                    if width_resp.changed() {
                        ui.data_mut(|d| d.insert_temp(width_id, width_text.clone()));
                        if let Ok(parsed) = width_text.trim().parse::<i64>() {
                            if parsed >= 1 && parsed != field.width {
                                field.width = parsed;
                                changed = true;
                            }
                        }
                    } else if !width_resp.has_focus() {
                        ui.data_mut(|d| d.remove_temp::<String>(width_id));
                    }

                    let mut ty = field.ty.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ty)
                                .id(egui::Id::new(format!("read-delimited-field-type-{idx}")))
                                .font(font.clone())
                                .hint_text("type")
                                .desired_width(72.0),
                        )
                        .changed()
                    {
                        field.ty = (!ty.trim().is_empty()).then_some(ty);
                        changed = true;
                    }
                });
                let trim_key = if field.trim { "true" } else { "false" };
                if let Some(choice) = choice_row(ui, &TRIM_OPTIONS, trim_key) {
                    field.trim = choice == "true";
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
            }
        });
    if let Some(idx) = remove_at {
        for i in idx..fields.len() {
            ui.data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new(format!("read-delimited-field-start-{i}")));
                d.remove_temp::<String>(egui::Id::new(format!("read-delimited-field-width-{i}")));
            });
        }
        fields.remove(idx);
        changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add field").font(font))
        .clicked()
    {
        let existing: Vec<String> = fields.iter().map(|f| f.name.clone()).collect();
        let next_start = fields.last().map_or(1, |f| f.start.saturating_add(f.width));
        fields.push(FieldEntry {
            name: free_column_name("col", &existing),
            start: next_start,
            width: 10,
            ty: None,
            trim: true,
        });
        changed = true;
    }
    if changed {
        draft.set("fields", format_fields(&fields));
    }
    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-delimited-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = match draft.value("mode").map(str::trim) {
            Some("fixed_width") => "fixed_width",
            _ => "delimited",
        };
        if let Some(next) = choice_row(ui, &MODES, mode) {
            switch_mode(draft, next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE PATH OR GLOB");
        if let Some(next) = text_field(
            ui,
            draft,
            "path",
            "read-delimited-path",
            "./data.csv or folder/*.tsv",
        ) {
            draft.set("path", next);
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "SKIP LEADING LINES");
        if let Some(next) = stepped_int_field(
            ui,
            cx,
            draft,
            &SteppedIntField {
                key: "skip",
                id: "read-delimited-skip",
                prefix: "Skip",
                suffix: "lines",
                hint: "0",
                bounds: (0, 1_000_000),
            },
        ) {
            draft.set("skip", next);
            changed = true;
        }

        let current_mode = match draft.value("mode").map(str::trim) {
            Some("fixed_width") => "fixed_width",
            _ => "delimited",
        };
        if current_mode == "fixed_width" {
            if draw_fixed_width_fields(draft, ui, cx) {
                changed = true;
            }
        } else if draw_delimited_options(draft, ui, cx) {
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Relative paths resolve against the Protocol folder. Globs and URLs run on Run.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-delimited",
    verb: "read-delimited",
    stage: Stage::Connect,
    icon: "file",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "delimited",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-delimited`'s slot.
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
            long_name: "read-delimited".to_string(),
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
    fn begin_starts_empty_delimited_draft_with_no_cursor_table() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins without a cursor table");
        assert_eq!(draft.long_name, "read-delimited");
        assert_eq!(draft.on, None);
        assert!(draft.values.is_empty());
    }

    #[test]
    fn switching_modes_clears_incompatible_arguments() {
        let mut draft = Draft::empty("read-delimited");
        draft.set("path", "sample.txt".to_string());
        draft.set("delimiter", ";".to_string());
        draft.set("header", "true".to_string());
        draft.set("all_varchar", "true".to_string());
        draft.set("null_values", "NA".to_string());

        switch_mode(&mut draft, "fixed_width");
        assert_eq!(draft.value("mode"), Some("fixed_width"));
        assert_eq!(draft.value("path"), Some("sample.txt"));
        for key in DELIMITED_ONLY_KEYS {
            assert_eq!(draft.value(key), Some(""), "{key} cleared");
        }
        let fields = parse_fields(draft.value("fields").expect("starter fields"));
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].start, 1);

        switch_mode(&mut draft, "delimited");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("fields"), Some(""));
        assert_eq!(draft.value("path"), Some("sample.txt"));
    }

    #[test]
    fn request_preserves_whitespace_delimiters_and_omits_empty() {
        let mut draft = Draft::empty("read-delimited");
        draft.set("path", "sample.tsv".to_string());
        draft.set("delimiter", "\t".to_string());
        assert!(
            draft
                .request()
                .args
                .iter()
                .any(|(k, v)| k == "delimiter" && v == "\t"),
            "tab delimiter must stay in request args: {:?}",
            draft.request().args
        );

        draft.set("delimiter", " ".to_string());
        assert!(
            draft
                .request()
                .args
                .iter()
                .any(|(k, v)| k == "delimiter" && v == " "),
            "space delimiter must stay in request args: {:?}",
            draft.request().args
        );

        draft.set("delimiter", String::new());
        assert!(
            !draft.request().args.iter().any(|(k, _)| k == "delimiter"),
            "empty auto-detect delimiter is omitted"
        );
    }
}
