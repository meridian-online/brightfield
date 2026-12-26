//! `write-delimited` in the window: write a table to a CSV, TSV,
//! custom-delimited or fixed-width text file with explicit formatting options.
//!
//! It starts from the command palette, the Publish ribbon tab, or the Data menu
//! via the shared Destination modal (`Start::DestinationModal`), previews the
//! rows (or padded `line` preview in `fixed_width` mode) on the locked preview
//! connection without writing to disk, keeps on Enter (`<table>_delimited`),
//! saves through `arc`, and edits saved steps in place via `Edit step`.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{
    bool_toggle, caption, choice_row, column_checklist, header_on, header_value, note, on_or_unset,
    parse_column_list, scroll_form, text_field, toggle_in_pick_order,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};
use crate::protocol::ui_font;

/// Maximum height of the scrollable fixed-width columns editor.
const FIELDS_LIST_MAX_HEIGHT: f32 = 180.0;

/// Default width seeded for a new fixed-width column entry.
const DEFAULT_FIELD_WIDTH: i64 = 32;

const MODES: [(&str, &str); 2] = [("delimited", "delimited"), ("fixed_width", "fixed width")];

const DELIMITER_PRESETS: [(&str, &str); 5] = [
    ("", "auto"),
    (",", ","),
    (";", ";"),
    ("|", "|"),
    ("\t", "tab"),
];

const COMPRESSIONS: [(&str, &str); 4] = [
    ("", "auto"),
    ("none", "none"),
    ("gzip", "gzip"),
    ("zstd", "zstd"),
];

const ALIGNMENTS: [(&str, &str); 2] = [("left", "left"), ("right", "right")];

const DELIMITED_ONLY_KEYS: [&str; 9] = [
    "delimiter",
    "header",
    "quote",
    "escape",
    "quote_all",
    "null_text",
    "date_format",
    "timestamp_format",
    "partition_by",
];

/// One column entry in `write-delimited`'s `fields` JSON array (`fixed_width` mode).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct FixedField {
    column: String,
    width: i64,
    #[serde(default = "default_left", skip_serializing_if = "is_left")]
    align: String,
}

fn default_left() -> String {
    "left".to_string()
}

fn is_left(value: &str) -> bool {
    value == "left"
}

fn parse_fields(text: &str) -> Vec<FixedField> {
    serde_json::from_str::<Vec<FixedField>>(text).unwrap_or_default()
}

fn format_fields(entries: &[FixedField]) -> String {
    serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
}

fn starter_fields(columns: &[String]) -> Vec<FixedField> {
    let seeded: Vec<FixedField> = columns
        .iter()
        .take(4)
        .map(|col| FixedField {
            column: col.clone(),
            width: DEFAULT_FIELD_WIDTH,
            align: default_left(),
        })
        .collect();
    if seeded.is_empty() {
        vec![FixedField {
            column: "col_1".to_string(),
            width: DEFAULT_FIELD_WIDTH,
            align: default_left(),
        }]
    } else {
        seeded
    }
}

fn is_fixed_width(draft: &Draft) -> bool {
    draft.value("mode").map(str::trim) == Some("fixed_width")
}

/// Destination mode and picker capabilities for `draft` as it stands.
#[must_use]
fn destination_options(draft: &Draft) -> (bool, DestinationOptions) {
    let fixed = is_fixed_width(draft);
    let partitioned =
        !fixed && !parse_column_list(draft.value("partition_by").unwrap_or_default()).is_empty();
    (
        partitioned,
        DestinationOptions {
            default_ext: "csv",
            allow_directory: !fixed,
            allow_remote: !partitioned,
            inside_only: false,
        },
    )
}

/// Switch between `delimited` and `fixed_width`, clearing incompatible keys.
fn switch_mode(draft: &mut Draft, columns: &[String], next: &'static str) {
    if next == "fixed_width" {
        draft.set("mode", "fixed_width".to_string());
        for key in DELIMITED_ONLY_KEYS {
            draft.set(key, String::new());
        }
        if parse_fields(draft.value("fields").unwrap_or_default()).is_empty() {
            draft.set("fields", format_fields(&starter_fields(columns)));
        }
    } else {
        draft.set("mode", String::new());
        draft.set("fields", String::new());
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let Some(table) = b.table else {
        return Err("Write a CSV or delimited file needs a table.".to_string());
    };
    let mut draft = Draft::empty("write-delimited");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn draw_compression(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "COMPRESSION");
    let current = draft
        .value("compression")
        .map(str::trim)
        .unwrap_or_default();
    if let Some(choice) = choice_row(ui, &COMPRESSIONS, current) {
        draft.set("compression", choice.to_string());
        return true;
    }
    false
}

fn draw_delimited_options(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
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
                .id(egui::Id::new("write-delimited-delimiter"))
                .font(font.clone())
                .hint_text("auto (tab for .tsv, comma otherwise)")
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
    caption(ui, cx, "HEADER AND QUOTING");
    if let Some(next) = bool_toggle(ui, cx, "Include header row", header_on(draft)) {
        draft.set("header", header_value(next));
        changed = true;
    }
    let quote_all = draft.value("quote_all").map(str::trim) == Some("true");
    if let Some(next) = bool_toggle(ui, cx, "Quote every value", quote_all) {
        draft.set("quote_all", on_or_unset(next));
        changed = true;
    }
    ui.horizontal(|ui| {
        let mut quote = draft.value("quote").unwrap_or_default().to_string();
        if ui
            .add(
                egui::TextEdit::singleline(&mut quote)
                    .id(egui::Id::new("write-delimited-quote"))
                    .font(font.clone())
                    .hint_text("quote (\")")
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
                    .id(egui::Id::new("write-delimited-escape"))
                    .font(font)
                    .hint_text("escape (quote)")
                    .desired_width(96.0),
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
        "null_text",
        "write-delimited-null-text",
        "null string (empty by default)",
    ) {
        draft.set("null_text", next);
        changed = true;
    }

    if draw_compression(draft, ui, cx) {
        changed = true;
    }

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "DATE AND TIMESTAMP FORMATS (OPTIONAL)");
    if let Some(next) = text_field(
        ui,
        draft,
        "date_format",
        "write-delimited-date-format",
        "date strftime (e.g. %d/%m/%Y)",
    ) {
        draft.set("date_format", next);
        changed = true;
    }
    if let Some(next) = text_field(
        ui,
        draft,
        "timestamp_format",
        "write-delimited-timestamp-format",
        "timestamp strftime (e.g. %Y-%m-%dT%H:%M:%S)",
    ) {
        draft.set("timestamp_format", next);
        changed = true;
    }

    if !cx.begin.columns.is_empty() {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "PARTITION BY (OPTIONAL)");
        let selected = parse_column_list(draft.value("partition_by").unwrap_or_default());
        if let Some(clicked) = column_checklist(
            ui,
            cx,
            "write-delimited-partition-by",
            cx.begin.columns,
            &selected,
        ) {
            let next =
                toggle_in_pick_order(draft.value("partition_by").unwrap_or_default(), &clicked);
            draft.set("partition_by", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Partitioned exports write a local folder of column=value subfolders.",
        );
    }

    changed
}

fn draw_fixed_width_options(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> bool {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    ui.add_space(spacing::SPACE_4);
    caption(ui, cx, "FIXED-WIDTH COLUMNS");
    let mut fields = parse_fields(draft.value("fields").unwrap_or_default());
    if fields.is_empty() {
        fields = starter_fields(cx.begin.columns);
        changed = true;
    }
    let mut remove_at = None;
    let count = fields.len();
    egui::ScrollArea::vertical()
        .id_salt("write-delimited-fields")
        .max_height(FIELDS_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, field) in fields.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("#{}", idx + 1))
                            .font(font.clone())
                            .color(muted),
                    );
                    if cx.begin.columns.is_empty() {
                        let mut column = field.column.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut column)
                                    .id(egui::Id::new(format!("write-delimited-field-col-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("column")
                                    .desired_width(120.0),
                            )
                            .changed()
                        {
                            field.column = column;
                            changed = true;
                        }
                    } else {
                        egui::ComboBox::from_id_salt(("write-delimited-field-col", idx))
                            .selected_text(
                                egui::RichText::new(&field.column)
                                    .font(font.clone())
                                    .color(primary),
                            )
                            .width(124.0)
                            .show_ui(ui, |ui| {
                                for col in cx.begin.columns {
                                    let active = field.column.eq_ignore_ascii_case(col);
                                    if ui
                                        .selectable_label(
                                            active,
                                            egui::RichText::new(col).font(font.clone()),
                                        )
                                        .clicked()
                                        && !active
                                    {
                                        field.column = col.clone();
                                        changed = true;
                                    }
                                }
                            });
                    }
                    let width_id = egui::Id::new(format!("write-delimited-field-width-{idx}"));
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
                            .desired_width(52.0),
                    );
                    if width_resp.changed() {
                        ui.data_mut(|d| d.insert_temp(width_id, width_text.clone()));
                        if let Ok(parsed) = width_text.trim().parse::<i64>() {
                            if (1..=1_000_000).contains(&parsed) && parsed != field.width {
                                field.width = parsed;
                                changed = true;
                            }
                        }
                    } else if !width_resp.has_focus() {
                        ui.data_mut(|d| d.remove_temp::<String>(width_id));
                    }
                    if count > 1
                        && ui
                            .small_button(egui::RichText::new("\u{00d7}").font(font.clone()))
                            .clicked()
                    {
                        remove_at = Some(idx);
                    }
                });
                let align_key = if field.align == "right" {
                    "right"
                } else {
                    "left"
                };
                if let Some(choice) = choice_row(ui, &ALIGNMENTS, align_key) {
                    field.align = choice.to_string();
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
            }
        });
    if let Some(idx) = remove_at {
        for i in idx..fields.len() {
            ui.data_mut(|d| {
                d.remove_temp::<String>(egui::Id::new(format!("write-delimited-field-width-{i}")));
            });
        }
        fields.remove(idx);
        changed = true;
    }
    if ui
        .button(egui::RichText::new("+ Add column").font(font))
        .clicked()
    {
        let next_col = cx
            .begin
            .columns
            .iter()
            .find(|col| !fields.iter().any(|f| f.column.eq_ignore_ascii_case(col)))
            .or_else(|| cx.begin.columns.first())
            .cloned()
            .unwrap_or_else(|| format!("col_{}", fields.len() + 1));
        fields.push(FixedField {
            column: next_col,
            width: DEFAULT_FIELD_WIDTH,
            align: default_left(),
        });
        changed = true;
    }
    if changed {
        draft.set("fields", format_fields(&fields));
    }
    note(
        ui,
        cx,
        "Values longer than their width or containing line breaks fail on Run. Missing values pad with spaces.",
    );

    if draw_compression(draft, ui, cx) {
        changed = true;
    }

    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut browse = None;
    let mut changed = false;
    scroll_form(ui, "write-delimited-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DESTINATION");
        let (directory, options) = destination_options(draft);
        match draft_field(ui, draft, "path", directory, options, cx.protocol_dir) {
            FormEvent::BrowseDestination(key, ask) => browse = Some((key, ask)),
            FormEvent::Changed => changed = true,
            _ => {}
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = if is_fixed_width(draft) {
            "fixed_width"
        } else {
            "delimited"
        };
        if let Some(next) = choice_row(ui, &MODES, mode) {
            switch_mode(draft, cx.begin.columns, next);
            changed = true;
        }

        if is_fixed_width(draft) {
            if draw_fixed_width_options(draft, ui, cx) {
                changed = true;
            }
        } else if draw_delimited_options(draft, ui, cx) {
            changed = true;
        }
    });
    if let Some((key, ask)) = browse {
        FormEvent::BrowseDestination(key, ask)
    } else if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "write-delimited",
    verb: "write-delimited",
    stage: Stage::Publish,
    icon: "file",
    starts: &[Start::DestinationModal {
        default_ext: "csv",
        allow_directory: true,
        allow_remote: true,
    }],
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

/// `write-delimited`'s slot.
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
            long_name: "write-delimited".to_string(),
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
    fn begin_requires_table_and_sets_on() {
        let d = desc();
        let q = |s: &str| s.to_string();
        let err = begin(&Begin {
            start: UI.starts[0],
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
        .expect_err("requires a table");
        assert!(err.starts_with("Write a CSV or delimited file"), "{err}");

        let draft = begin(&Begin {
            start: UI.starts[0],
            table: Some("orders"),
            column: None,
            columns: &[],
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.on.as_deref(), Some("orders"));
    }

    #[test]
    fn switching_modes_clears_incompatible_arguments_and_seeds_fields() {
        let mut draft = Draft::empty("write-delimited");
        draft.on = Some("orders".to_string());
        draft.set("path", "exports/orders.txt".to_string());
        draft.set("delimiter", ";".to_string());
        draft.set("header", "false".to_string());
        draft.set("quote", "'".to_string());
        draft.set("escape", "\\".to_string());
        draft.set("quote_all", "true".to_string());
        draft.set("null_text", "NA".to_string());
        draft.set("date_format", "%Y-%m-%d".to_string());
        draft.set("timestamp_format", "%Y-%m-%dT%H:%M:%S".to_string());
        draft.set("partition_by", "region".to_string());
        draft.set("compression", "gzip".to_string());

        let cols = vec!["id".to_string(), "region".to_string(), "amount".to_string()];
        switch_mode(&mut draft, &cols, "fixed_width");
        assert_eq!(draft.value("mode"), Some("fixed_width"));
        assert_eq!(draft.value("path"), Some("exports/orders.txt"));
        assert_eq!(draft.value("compression"), Some("gzip"));
        for key in DELIMITED_ONLY_KEYS {
            assert_eq!(draft.value(key), Some(""), "{key} cleared");
        }
        let fields = parse_fields(draft.value("fields").expect("starter fields"));
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0].column, "id");
        assert_eq!(fields[0].width, DEFAULT_FIELD_WIDTH);
        assert_eq!(fields[0].align, "left");

        let (dir, opts) = destination_options(&draft);
        assert!(!dir);
        assert!(!opts.allow_directory);
        assert!(opts.allow_remote);

        switch_mode(&mut draft, &cols, "delimited");
        assert_eq!(draft.value("mode"), Some(""));
        assert_eq!(draft.value("fields"), Some(""));
        assert_eq!(draft.value("compression"), Some("gzip"));
    }

    #[test]
    fn partition_by_switches_destination_options_to_local_directory() {
        let mut draft = Draft::empty("write-delimited");
        let (dir, opts) = destination_options(&draft);
        assert!(!dir);
        assert!(opts.allow_directory);
        assert!(opts.allow_remote);

        draft.set("partition_by", "region".to_string());
        let (dir, opts) = destination_options(&draft);
        assert!(dir);
        assert!(opts.allow_directory);
        assert!(!opts.allow_remote);
    }

    #[test]
    fn fixed_field_json_omits_default_left_alignment() {
        let fields = vec![
            FixedField {
                column: "id".to_string(),
                width: 8,
                align: "left".to_string(),
            },
            FixedField {
                column: "amount".to_string(),
                width: 12,
                align: "right".to_string(),
            },
        ];
        let encoded = format_fields(&fields);
        assert_eq!(
            encoded,
            r#"[{"column":"id","width":8},{"column":"amount","width":12,"align":"right"}]"#
        );
        assert_eq!(parse_fields(&encoded), fields);
    }

    #[test]
    fn request_preserves_tab_and_space_delimiters() {
        let mut draft = Draft::empty("write-delimited");
        draft.on = Some("orders".to_string());
        draft.set("path", "exports/orders.tsv".to_string());
        draft.set("delimiter", "\t".to_string());
        assert!(draft
            .request()
            .args
            .iter()
            .any(|(k, v)| k == "delimiter" && v == "\t"));
        draft.set("delimiter", " ".to_string());
        assert!(draft
            .request()
            .args
            .iter()
            .any(|(k, v)| k == "delimiter" && v == " "));
    }
}
