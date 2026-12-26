//! `read-elements` in the window: extract rows by XPath from saved HTML or XML
//! files into a table, asked in a form in the inspector's Operation section.
//!
//! It starts from the Connect ribbon tab, the Protocol menu, or the command
//! palette. A local file or glob previews live on a fresh bounded connection
//! with the `webbed` extension verified and loaded before locking; a URL or
//! `~` path is checked through arc and read on Run. Switching `format` to
//! `html` clears `namespaces` because `arc` accepts XML namespaces with `xml`
//! (`switching_format_to_html_clears_xml_namespaces`). Enter keeps the step
//! (`table_elements`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{caption, choice_row, free_column_name, note, scroll_form, text_field};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::protocol::ui_font;

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-elements-path";
/// The id of the form's `rows` XPath text field.
pub const ROWS_FIELD: &str = "read-elements-rows";

/// Maximum height of the scrollable `fields` column-extraction list.
const FIELDS_LIST_MAX_HEIGHT: f32 = 176.0;
/// Maximum height of the scrollable XML `namespaces` bindings list.
const NAMESPACES_LIST_MAX_HEIGHT: f32 = 120.0;

const FORMATS: [(&str, &str); 2] = [("html", "HTML"), ("xml", "XML")];

/// One column extraction rule in `read-elements`'s `fields` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ElementFieldEntry {
    name: String,
    path: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    ty: Option<String>,
}

/// One XML namespace prefix binding in `read-elements`'s `namespaces` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NamespaceEntry {
    prefix: String,
    uri: String,
}

fn parse_fields(text: &str) -> Vec<ElementFieldEntry> {
    serde_json::from_str::<Vec<ElementFieldEntry>>(text).unwrap_or_default()
}

fn format_fields(entries: &[ElementFieldEntry]) -> String {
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

fn active_format(draft: &Draft) -> &'static str {
    match draft.value("format").map(str::trim) {
        Some("xml") => "xml",
        _ => "html",
    }
}

/// Set `format` (`"html"` or `"xml"`), clearing `namespaces` when switching to
/// `"html"` because `arc` refuses namespaces on HTML
/// (`switching_format_to_html_clears_xml_namespaces`).
pub fn set_format(draft: &mut Draft, format: &'static str) {
    draft.set("format", format.to_string());
    if format == "html" {
        draft.set("namespaces", String::new());
    }
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-elements");
    draft.set("format", "html".to_string());
    draft.set("rows", "//tr".to_string());
    draft.set(
        "fields",
        format_fields(&[ElementFieldEntry {
            name: "value".to_string(),
            path: ".".to_string(),
            ty: None,
        }]),
    );
    draft.focus = Some("path");
    Ok(draft)
}

fn draw_fields_editor(ui: &mut egui::Ui, cx: &FormCx<'_>, draft: &mut Draft) -> bool {
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    let mut entries = parse_fields(draft.value("fields").unwrap_or_default());
    let mut changed = false;
    let mut remove_at = None;
    let can_remove = entries.len() > 1;

    egui::ScrollArea::vertical()
        .id_salt("read-elements-fields")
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
                                .id(egui::Id::new(format!("read-elements-field-name-{idx}")))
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
                                .id(egui::Id::new(format!("read-elements-field-type-{idx}")))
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
                let mut path = entry.path.clone();
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut path)
                            .id(egui::Id::new(format!("read-elements-field-path-{idx}")))
                            .font(font.clone())
                            .text_color(primary)
                            .hint_text("relative XPath (e.g. td[2], a/@href, or .)")
                            .desired_width(f32::INFINITY),
                    )
                    .changed()
                {
                    entry.path = path;
                    changed = true;
                }
                ui.add_space(spacing::SPACE_2);
            }
        });

    if let Some(idx) = remove_at {
        entries.remove(idx);
        changed = true;
    }

    if ui.small_button("+ Add column").clicked() {
        let taken: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
        let next_name = free_column_name("field", &taken);
        entries.push(ElementFieldEntry {
            name: next_name,
            path: ".".to_string(),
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
            .id_salt("read-elements-namespaces")
            .max_height(NAMESPACES_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (idx, entry) in entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let mut prefix = entry.prefix.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut prefix)
                                    .id(egui::Id::new(format!("read-elements-ns-prefix-{idx}")))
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
                                    .id(egui::Id::new(format!("read-elements-ns-uri-{idx}")))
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
                    ui.add_space(spacing::SPACE_1);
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
            uri: String::new(),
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
    scroll_form(ui, "read-elements-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE OR GLOB");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, "./raw/page.html") {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "Local files and globs preview live; remote URLs and ~ paths run on Run.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FORMAT");
        let current_format = active_format(draft);
        if let Some(next) = choice_row(ui, &FORMATS, current_format) {
            set_format(draft, next);
            changed = true;
        }
        note(
            ui,
            cx,
            "HTML mends malformed markup like a browser; XML requires well-formed input.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "ROW XPATH");
        if let Some(next) = text_field(ui, draft, "rows", ROWS_FIELD, "//table[@id='prices']//tr") {
            draft.set("rows", next);
            changed = true;
        }
        note(
            ui,
            cx,
            "XPath of the repeating elements that each make a row.",
        );

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "COLUMNS");
        if draw_fields_editor(ui, cx, draft) {
            changed = true;
        }
        note(
            ui,
            cx,
            "Relative XPath downward from each row element (for example td[2], a/@href, or .).",
        );

        if active_format(draft) == "xml" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "NAMESPACES (OPTIONAL)");
            if draw_namespaces_editor(ui, cx, draft) {
                changed = true;
            }
            note(
                ui,
                cx,
                "Prefix bindings used by XML XPath expressions, including default namespaces.",
            );
        }

        ui.add_space(spacing::SPACE_2);
        note(ui, cx, "Uses the webbed DuckDB extension.");
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-elements",
    verb: "read-elements",
    stage: Stage::Connect,
    icon: "code",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "elements",
        from: By::Nothing,
        with_by: false,
    },
};

/// `read-elements`'s slot.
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
            long_name: "read-elements".to_string(),
            title: String::new(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            reads: Vec::new(),
            parameters: Vec::new(),
            needed_together: Vec::new(),
        }
    }

    fn begun() -> Draft {
        let d = desc();
        let q = |s: &str| s.to_string();
        begin(&Begin {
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
        .expect("begins without a cursor table")
    }

    #[test]
    fn begin_opens_with_html_format_and_initial_column() {
        let draft = begun();
        assert_eq!(draft.long_name, "read-elements");
        assert_eq!(draft.on, None);
        assert_eq!(draft.value("format"), Some("html"));
        assert_eq!(draft.value("rows"), Some("//tr"));
        assert_eq!(draft.focus, Some("path"));
        let fields = parse_fields(draft.value("fields").expect("initial fields"));
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "value");
        assert_eq!(fields[0].path, ".");
    }

    #[test]
    fn switching_format_to_html_clears_xml_namespaces() {
        let mut draft = begun();
        set_format(&mut draft, "xml");
        assert_eq!(draft.value("format"), Some("xml"));
        draft.set(
            "namespaces",
            format_namespaces(&[NamespaceEntry {
                prefix: "ns".to_string(),
                uri: "https://example.org/ns".to_string(),
            }]),
        );
        assert!(draft.value("namespaces").is_some_and(|v| !v.is_empty()));

        set_format(&mut draft, "html");
        assert_eq!(draft.value("format"), Some("html"));
        assert_eq!(draft.value("namespaces"), Some(""));
    }

    #[test]
    fn fields_and_namespaces_round_trip_valid_arc_requests() {
        let html_args = serde_json::json!({
            "path": "raw/page.html",
            "format": "html",
            "rows": "//table//tr",
            "fields": [
                { "name": "title", "path": "td[1]" },
                { "name": "amount", "path": "td[2]", "type": "DOUBLE" }
            ]
        });
        let html_sql = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "read-elements",
            on: None,
            reads: &serde_json::Map::new(),
            name: "table_elements",
            arguments: html_args.as_object().expect("object"),
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
        })
        .expect("html read-elements compiles in arc");
        assert!(html_sql.model.contains("LOAD webbed;"));
        assert!(html_sql.model.contains("html_extract_text"));

        let xml_args = serde_json::json!({
            "path": "raw/items.xml",
            "format": "xml",
            "rows": "//ns:item",
            "fields": [
                { "name": "id", "path": "@id", "type": "INTEGER" },
                { "name": "label", "path": "ns:label" }
            ],
            "namespaces": [
                { "prefix": "ns", "uri": "https://example.org/items" }
            ]
        });
        let xml_sql = arc::spec::operation_model(&arc::spec::OperationRequest {
            long_name: "read-elements",
            on: None,
            reads: &serde_json::Map::new(),
            name: "table_elements",
            arguments: xml_args.as_object().expect("object"),
            description: None,
            stage: None,
            group: None,
            tags: &[],
            secrets: &[],
        })
        .expect("xml read-elements compiles in arc");
        assert!(xml_sql.model.contains("LOAD webbed;"));
        assert!(xml_sql.model.contains("xml_extract_elements"));
    }
}
