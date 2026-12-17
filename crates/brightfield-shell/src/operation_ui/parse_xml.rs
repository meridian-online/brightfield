//! `parse-xml` in the window: extract scalar text, multiple fields, text
//! lists, XML fragments, or attribute structs from an XML column using XPath,
//! convert XML to JSON, or validate well-formedness via DuckDB's `webbed`
//! extension, asked in a form in the inspector's Operation section.
//!
//! It starts from `ctrl-m` on a cell, from "Parse XML values" on a column
//! header's menu, from the Shape ribbon tab, from the Data menu, or from the
//! palette. It opens in `extract` mode on the cursor's column (`xpath = "/*"`
//! into `<col>_text`), loading `webbed` before the preview connection locks.

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{
    bool_toggle, caption, choice_row, column_single_select, free_column_name, note, scroll_form,
    text_field,
};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// Maximum height of the scrollable multi-field list so controls below stay in
/// reach at narrow viewports.
const FIELDS_LIST_MAX_HEIGHT: f32 = 176.0;
/// Maximum height of the scrollable XML namespace bindings list.
const NAMESPACES_LIST_MAX_HEIGHT: f32 = 120.0;

const MODES: [(&str, &str); 6] = [
    ("extract", "extract"),
    ("extract_all", "all matches"),
    ("extract_elements", "elements"),
    ("attributes", "attributes"),
    ("to_json", "to JSON"),
    ("validate", "validate"),
];

const EXTRACT_SHAPES: [(&str, &str); 2] =
    [("single", "single field"), ("fields", "multiple fields")];

/// The id of the form's `xpath` text field.
pub const XPATH_FIELD: &str = "parse-xml-xpath";
/// The id of the form's `into` output column text field.
pub const INTO_FIELD: &str = "parse-xml-into";
/// The id of the form's optional `type` cast text field.
pub const TYPE_FIELD: &str = "parse-xml-type";

/// One multi-field extraction entry in `parse-xml`'s `fields` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct XmlFieldEntry {
    name: String,
    xpath: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    ty: Option<String>,
}

/// One XML namespace prefix binding in `parse-xml`'s `namespaces` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NamespaceEntry {
    prefix: String,
    uri: String,
}

fn parse_fields(text: &str) -> Vec<XmlFieldEntry> {
    serde_json::from_str::<Vec<XmlFieldEntry>>(text).unwrap_or_default()
}

fn format_fields(entries: &[XmlFieldEntry]) -> String {
    if entries.is_empty() {
        String::new()
    } else {
        serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
    }
}

fn parse_namespaces(text: &str) -> Vec<NamespaceEntry> {
    serde_json::from_str::<Vec<NamespaceEntry>>(text).unwrap_or_default()
}

fn format_namespaces(entries: &[NamespaceEntry]) -> String {
    if entries.is_empty() {
        String::new()
    } else {
        serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
    }
}

fn active_mode(draft: &Draft) -> &'static str {
    match draft.value("mode").map(str::trim) {
        Some("extract_all") => "extract_all",
        Some("extract_elements") => "extract_elements",
        Some("attributes") => "attributes",
        Some("to_json") => "to_json",
        Some("validate") => "validate",
        _ => "extract",
    }
}

fn uses_multi_fields(draft: &Draft) -> bool {
    active_mode(draft) == "extract"
        && (draft.form_mode == Some("fields")
            || draft.value("fields").is_some_and(|v| !v.trim().is_empty()))
}

fn default_into_suffix(mode: &str) -> &'static str {
    match mode {
        "extract_all" => "matches",
        "extract_elements" => "elements",
        "attributes" => "attrs",
        "to_json" => "json",
        "validate" => "valid",
        _ => "text",
    }
}

fn default_into_name(col: &str, mode: &str, existing: &[String]) -> String {
    free_column_name(&format!("{col}_{}", default_into_suffix(mode)), existing)
}

fn is_auto_into(current: &str, col: &str, existing: &[String]) -> bool {
    MODES
        .iter()
        .any(|(m, _)| default_into_name(col, m, existing).eq_ignore_ascii_case(current))
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let column = b
        .column
        .ok_or_else(|| format!("{} needs a column.", super::title("parse-xml")))?;
    let mut draft = Draft::empty("parse-xml");
    draft.on = b.table.map(str::to_string);
    draft.set("column", column.to_string());
    draft.set("xpath", "/*".to_string());
    draft.set("into", default_into_name(column, "extract", b.columns));
    draft.focus = Some("xpath");
    Ok(draft)
}

/// Switch `parse-xml` mode, clearing mode-forbidden arguments and preserving
/// sensible live defaults.
fn set_mode(draft: &mut Draft, mode: &'static str, existing: &[String]) {
    let prev_mode = active_mode(draft);
    let col = draft
        .value("column")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("xml")
        .to_string();

    // If leaving multi-field `extract` mode, promote the first field back into
    // `into` / `xpath` so the next mode starts populated.
    if prev_mode == "extract" && uses_multi_fields(draft) {
        let fields = parse_fields(draft.value("fields").unwrap_or_default());
        if let Some(first) = fields.first() {
            if draft.value("into").is_none_or(|v| v.trim().is_empty())
                && !first.name.trim().is_empty()
            {
                draft.set("into", first.name.clone());
            }
            if draft.value("xpath").is_none_or(|v| v.trim().is_empty())
                && !first.xpath.trim().is_empty()
            {
                draft.set("xpath", first.xpath.clone());
            }
        }
    }

    if mode == "extract" {
        draft.set("mode", String::new());
    } else {
        draft.set("mode", mode.to_string());
    }
    draft.form_mode = None;
    draft.set("fields", String::new());

    match mode {
        "extract" if draft.value("xpath").is_none_or(|v| v.trim().is_empty()) => {
            draft.set("xpath", "/*".to_string());
        }
        "extract_all" | "extract_elements" | "attributes" => {
            draft.set("type", String::new());
            if draft.value("xpath").is_none_or(|v| v.trim().is_empty()) {
                draft.set("xpath", "/*".to_string());
            }
        }
        "to_json" | "validate" => {
            draft.set("xpath", String::new());
            draft.set("type", String::new());
            draft.set("namespaces", String::new());
        }
        _ => {}
    }

    let cur_into = draft.value("into").unwrap_or_default().trim().to_string();
    if cur_into.is_empty() || is_auto_into(&cur_into, &col, existing) {
        draft.set("into", default_into_name(&col, mode, existing));
    }
}

/// Switch between single-field and multi-field `extract` mode, keeping
/// `fields` strictly mutually exclusive with `xpath`, `into`, and `type`.
fn set_extract_shape(draft: &mut Draft, shape: &'static str, existing: &[String]) {
    let col = draft
        .value("column")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("xml")
        .to_string();
    if shape == "fields" {
        let name = draft
            .value("into")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map_or_else(
                || default_into_name(&col, "extract", existing),
                str::to_string,
            );
        let xpath = draft
            .value("xpath")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("/*")
            .to_string();
        let ty = draft
            .value("type")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string);
        draft.set("xpath", String::new());
        draft.set("into", String::new());
        draft.set("type", String::new());
        let mut entries = parse_fields(draft.value("fields").unwrap_or_default());
        if entries.is_empty() {
            entries.push(XmlFieldEntry { name, xpath, ty });
        }
        draft.set("fields", format_fields(&entries));
        draft.form_mode = Some("fields");
    } else {
        let entries = parse_fields(draft.value("fields").unwrap_or_default());
        draft.set("fields", String::new());
        draft.form_mode = Some("single");
        if let Some(first) = entries.first() {
            draft.set("into", first.name.clone());
            draft.set("xpath", first.xpath.clone());
            draft.set("type", first.ty.clone().unwrap_or_default());
        } else {
            draft.set("into", default_into_name(&col, "extract", existing));
            draft.set("xpath", "/*".to_string());
        }
    }
}

fn draw_fields_editor(
    ui: &mut egui::Ui,
    cx: &FormCx<'_>,
    draft: &mut Draft,
    existing: &[String],
) -> bool {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    let mut entries = parse_fields(draft.value("fields").unwrap_or_default());
    let mut changed = false;
    let mut remove_at = None;
    let can_remove = entries.len() > 1;

    egui::ScrollArea::vertical()
        .id_salt("parse-xml-fields")
        .max_height(FIELDS_LIST_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (idx, entry) in entries.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("#{}", idx + 1))
                            .font(font.clone())
                            .color(muted),
                    );
                    let mut name = entry.name.clone();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut name)
                                .id(egui::Id::new(format!("parse-xml-field-name-{idx}")))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("column")
                                .desired_width(84.0),
                        )
                        .changed()
                    {
                        entry.name = name;
                        changed = true;
                    }
                    let mut ty = entry.ty.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut ty)
                                .id(egui::Id::new(format!("parse-xml-field-type-{idx}")))
                                .font(font.clone())
                                .text_color(primary)
                                .hint_text("type (optional)")
                                .desired_width(80.0),
                        )
                        .changed()
                    {
                        entry.ty = (!ty.trim().is_empty()).then_some(ty);
                        changed = true;
                    }
                    if can_remove && ui.small_button("\u{00d7}").clicked() {
                        remove_at = Some(idx);
                    }
                });
                let mut xpath = entry.xpath.clone();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut xpath)
                            .id(egui::Id::new(format!("parse-xml-field-xpath-{idx}")))
                            .font(font.clone())
                            .text_color(primary)
                            .hint_text("XPath (e.g. //title)")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    entry.xpath = xpath;
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
            }
        });

    if let Some(idx) = remove_at {
        entries.remove(idx);
        changed = true;
    }

    if ui.small_button("+ Add field").clicked() {
        let mut taken: Vec<String> = existing.to_vec();
        taken.extend(entries.iter().map(|e| e.name.clone()));
        let next_name = free_column_name("field", &taken);
        entries.push(XmlFieldEntry {
            name: next_name,
            xpath: "/*".to_string(),
            ty: None,
        });
        changed = true;
    }

    if changed {
        draft.set("fields", format_fields(&entries));
    }
    changed
}

fn next_namespace_prefix(entries: &[NamespaceEntry]) -> String {
    let taken = |candidate: &str| entries.iter().any(|e| e.prefix == candidate);
    if !taken("ns") {
        return "ns".to_string();
    }
    (2..)
        .map(|n| format!("ns{n}"))
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| "ns2".to_string())
}

fn draw_namespaces_editor(ui: &mut egui::Ui, cx: &FormCx<'_>, draft: &mut Draft) -> bool {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let font = ui_font();

    let mut entries = parse_namespaces(draft.value("namespaces").unwrap_or_default());
    let mut changed = false;
    let mut remove_at = None;

    if !entries.is_empty() {
        egui::ScrollArea::vertical()
            .id_salt("parse-xml-namespaces")
            .max_height(NAMESPACES_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, entry) in entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let mut prefix = entry.prefix.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut prefix)
                                    .id(egui::Id::new(format!("parse-xml-ns-prefix-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("prefix")
                                    .desired_width(60.0),
                            )
                            .changed()
                        {
                            entry.prefix = prefix;
                            changed = true;
                        }
                        let mut uri = entry.uri.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut uri)
                                    .id(egui::Id::new(format!("parse-xml-ns-uri-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("https://example.org/ns")
                                    .desired_width(f32::INFINITY),
                            )
                            .changed()
                        {
                            entry.uri = uri;
                            changed = true;
                        }
                        if ui.small_button("\u{00d7}").clicked() {
                            remove_at = Some(idx);
                        }
                    });
                }
            });
    }

    if let Some(idx) = remove_at {
        entries.remove(idx);
        changed = true;
    }

    if ui.small_button("+ Add namespace").clicked() {
        let prefix = next_namespace_prefix(&entries);
        entries.push(NamespaceEntry {
            prefix,
            uri: "http://example.com/ns".to_string(),
        });
        changed = true;
    }

    if changed {
        draft.set("namespaces", format_namespaces(&entries));
    }
    changed
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "parse-xml-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "XML COLUMN");
        let col_now = draft.value("column").map(str::to_string);
        if let Some(Some(col)) = column_single_select(
            ui,
            cx,
            "parse-xml-column",
            cx.begin.columns,
            col_now.as_deref(),
            None,
        ) {
            let prev_col = col_now.as_deref().unwrap_or("xml");
            let mode = active_mode(draft);
            let cur_into = draft.value("into").unwrap_or_default().trim().to_string();
            draft.set("column", col.clone());
            if !uses_multi_fields(draft)
                && (cur_into.is_empty() || is_auto_into(&cur_into, prev_col, cx.begin.columns))
            {
                draft.set("into", default_into_name(&col, mode, cx.begin.columns));
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "MODE");
        let mode = active_mode(draft);
        if let Some(chosen) = choice_row(ui, &MODES, mode) {
            set_mode(draft, chosen, cx.begin.columns);
            changed = true;
        }
        note(
            ui,
            cx,
            "Uses the webbed DuckDB extension (loaded before preview locks).",
        );

        let mode = active_mode(draft);
        if mode == "extract" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "FIELDS");
            let shape = if uses_multi_fields(draft) {
                "fields"
            } else {
                "single"
            };
            if let Some(chosen) = choice_row(ui, &EXTRACT_SHAPES, shape) {
                set_extract_shape(draft, chosen, cx.begin.columns);
                changed = true;
            }
        }

        if uses_multi_fields(draft) {
            ui.add_space(spacing::SPACE_2);
            if draw_fields_editor(ui, cx, draft, cx.begin.columns) {
                changed = true;
            }
        } else {
            if matches!(
                mode,
                "extract" | "extract_all" | "extract_elements" | "attributes"
            ) {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "XPATH");
                if let Some(next) =
                    text_field(ui, draft, "xpath", XPATH_FIELD, "e.g. //item/name or /*")
                {
                    draft.set("xpath", next);
                    changed = true;
                }
            }

            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "OUTPUT COLUMN");
            if let Some(next) = text_field(ui, draft, "into", INTO_FIELD, "new column name") {
                draft.set("into", next);
                changed = true;
            }

            if mode == "extract" {
                ui.add_space(spacing::SPACE_4);
                caption(ui, cx, "CAST TO TYPE (OPTIONAL)");
                if let Some(next) =
                    text_field(ui, draft, "type", TYPE_FIELD, "e.g. INTEGER, DOUBLE, DATE")
                {
                    draft.set("type", next);
                    changed = true;
                }
            }
        }

        if matches!(
            mode,
            "extract" | "extract_all" | "extract_elements" | "attributes"
        ) {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "XML NAMESPACES (OPTIONAL)");
            if draw_namespaces_editor(ui, cx, draft) {
                changed = true;
            }
        }

        ui.add_space(spacing::SPACE_4);
        let keep_source = draft.value("keep_source").map(str::trim) != Some("false");
        if let Some(next) = bool_toggle(ui, cx, "Keep source XML column", keep_source) {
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
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "parse-xml",
    verb: "parse-xml",
    stage: Stage::Shape,
    icon: "schema",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "xml",
        from: By::Name("column"),
        with_by: false,
    },
};

/// `parse-xml`'s slot.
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
            long_name: "parse-xml".to_string(),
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
    fn begin_seeds_extract_defaults_and_mode_switches_clear_forbidden_args() {
        let cols = vec!["id".to_string(), "payload".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let mut draft = begin(&Begin {
            start: Start::Cell,
            table: Some("docs"),
            column: Some("payload"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        assert_eq!(draft.value("column"), Some("payload"));
        assert_eq!(draft.value("xpath"), Some("/*"));
        assert_eq!(draft.value("into"), Some("payload_text"));

        draft.set("type", "INTEGER".to_string());
        draft.set(
            "namespaces",
            r#"[{"prefix":"ns","uri":"http://example.com"}]"#.to_string(),
        );

        // Switching to multi-field extract clears xpath/into/type and carries them into `fields`.
        set_extract_shape(&mut draft, "fields", &cols);
        assert_eq!(draft.value("xpath"), Some(""));
        assert_eq!(draft.value("into"), Some(""));
        assert_eq!(draft.value("type"), Some(""));
        let fields = parse_fields(draft.value("fields").unwrap_or_default());
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "payload_text");
        assert_eq!(fields[0].xpath, "/*");
        assert_eq!(fields[0].ty.as_deref(), Some("INTEGER"));

        // Switching to `validate` clears xpath, type, fields, and namespaces.
        set_mode(&mut draft, "validate", &cols);
        assert_eq!(draft.value("mode"), Some("validate"));
        assert_eq!(draft.value("xpath"), Some(""));
        assert_eq!(draft.value("type"), Some(""));
        assert_eq!(draft.value("fields"), Some(""));
        assert_eq!(draft.value("namespaces"), Some(""));
        assert_eq!(draft.value("into"), Some("payload_valid"));

        // Switching to `extract_all` re-seeds xpath and updates auto-generated `into`.
        set_mode(&mut draft, "extract_all", &cols);
        assert_eq!(draft.value("mode"), Some("extract_all"));
        assert_eq!(draft.value("xpath"), Some("/*"));
        assert_eq!(draft.value("into"), Some("payload_matches"));
    }

    #[test]
    fn next_namespace_prefix_avoids_duplicates_after_removal() {
        let ns = |p: &str| NamespaceEntry {
            prefix: p.to_string(),
            uri: "http://example.com/ns".to_string(),
        };
        assert_eq!(next_namespace_prefix(&[]), "ns");
        assert_eq!(next_namespace_prefix(&[ns("ns")]), "ns2");
        assert_eq!(next_namespace_prefix(&[ns("ns2")]), "ns");
        assert_eq!(next_namespace_prefix(&[ns("ns"), ns("ns2")]), "ns3");
    }
}
