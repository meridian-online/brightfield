//! `map-schema` in the window: map, rename, cast, and fill columns so a table
//! fits a target schema, asked in a form in the inspector's Operation section.
//!
//! It starts from `shift-y` on a cell, from "Fit columns to a layout" on a
//! column header's menu, or from the palette. It opens with a 1-to-1 mapping
//! of the table's existing columns, so the preview renders at once and Enter
//! keeps the step (`<table>_mapped`).

use brightfield_workbench::chrome;
use meridian_design::{semantic, spacing};
use serde::{Deserialize, Serialize};

use super::form::{caption, choice_row, free_column_name, note, scroll_form};
use super::{
    Begin, By, Draft, FormCx, FormEvent, HeaderPart, Keeps, NameRule, OperationUi, Stage, Start,
};
use crate::protocol::ui_font;

/// Maximum height of the scrollable schema-mapping list so options below stay
/// in reach at narrow viewports.
const MAPPING_LIST_MAX_HEIGHT: f32 = 220.0;

const TRY_CAST_OPTIONS: [(&str, &str); 2] = [
    ("false", "strict cast"),
    ("true", "try_cast (null on error)"),
];

const KEEP_UNMAPPED_OPTIONS: [(&str, &str); 2] =
    [("false", "drop unmapped"), ("true", "keep unmapped")];

/// One target column entry in `map-schema`'s `mapping` JSON array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct MappingEntry {
    to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    ty: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
}

fn parse_mapping(text: &str) -> Vec<MappingEntry> {
    serde_json::from_str::<Vec<MappingEntry>>(text).unwrap_or_default()
}

fn format_mapping(entries: &[MappingEntry]) -> String {
    serde_json::to_string(entries).unwrap_or_else(|_| "[]".to_string())
}

fn opt_trimmed(text: String) -> Option<String> {
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let table = b
        .table
        .ok_or_else(|| format!("{} needs a table in front.", super::title("map-schema")))?;
    if b.columns.is_empty() {
        return Err(format!(
            "{} needs at least one column.",
            super::title("map-schema")
        ));
    }
    let entries: Vec<MappingEntry> = b
        .columns
        .iter()
        .map(|col| MappingEntry {
            to: col.clone(),
            from: Some(col.clone()),
            ty: None,
            default: None,
        })
        .collect();
    let mut draft = Draft::empty("map-schema");
    draft.on = Some(table.to_string());
    draft.set("mapping", format_mapping(&entries));
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    let sem = semantic(cx.mode.is_dark());
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let font = ui_font();

    scroll_form(ui, "map-schema-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "TARGET COLUMNS");
        let mut entries = parse_mapping(draft.value("mapping").unwrap_or_default());
        let mut remove_at: Option<usize> = None;

        egui::ScrollArea::vertical()
            .id_salt("map-schema-entries")
            .max_height(MAPPING_LIST_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let count = entries.len();
                for (idx, entry) in entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{}", idx + 1))
                                .font(font.clone())
                                .color(muted),
                        );
                        let mut to = entry.to.clone();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut to)
                                    .id(egui::Id::new(format!("map-schema-to-{idx}")))
                                    .font(font.clone())
                                    .text_color(primary)
                                    .hint_text("target column")
                                    .desired_width(120.0),
                            )
                            .changed()
                        {
                            entry.to = to;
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
                        let mut from = entry.from.clone().unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut from)
                                    .id(egui::Id::new(format!("map-schema-from-{idx}")))
                                    .font(font.clone())
                                    .hint_text("from column")
                                    .desired_width(84.0),
                            )
                            .changed()
                        {
                            entry.from = opt_trimmed(from);
                            changed = true;
                        }
                        let mut ty = entry.ty.clone().unwrap_or_default();
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut ty)
                                    .id(egui::Id::new(format!("map-schema-type-{idx}")))
                                    .font(font.clone())
                                    .hint_text("type")
                                    .desired_width(72.0),
                            )
                            .changed()
                        {
                            entry.ty = opt_trimmed(ty);
                            changed = true;
                        }
                    });

                    let mut default_expr = entry.default.clone().unwrap_or_default();
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut default_expr)
                                .id(egui::Id::new(format!("map-schema-default-{idx}")))
                                .font(font.clone())
                                .hint_text("default SQL expression (optional)")
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        entry.default = opt_trimmed(default_expr);
                        changed = true;
                    }
                    ui.add_space(spacing::SPACE_2);
                }
            });

        if let Some(idx) = remove_at {
            entries.remove(idx);
            changed = true;
        }

        if ui
            .button(egui::RichText::new("+ Add column").font(font.clone()))
            .clicked()
        {
            let existing: Vec<String> = entries.iter().map(|e| e.to.clone()).collect();
            entries.push(MappingEntry {
                to: free_column_name("new_column", &existing),
                from: None,
                ty: None,
                default: Some("NULL".to_string()),
            });
            changed = true;
        }

        if changed {
            draft.set("mapping", format_mapping(&entries));
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "CAST ERRORS");
        let try_cast = match draft.value("try_cast").map(str::trim) {
            Some("true") => "true",
            _ => "false",
        };
        if let Some(choice) = choice_row(ui, &TRY_CAST_OPTIONS, try_cast) {
            if choice == "false" {
                draft.set("try_cast", String::new());
            } else {
                draft.set("try_cast", "true".to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "UNMAPPED COLUMNS");
        let keep = match draft.value("keep_unmapped").map(str::trim) {
            Some("true") => "true",
            _ => "false",
        };
        if let Some(choice) = choice_row(ui, &KEEP_UNMAPPED_OPTIONS, keep) {
            if choice == "false" {
                draft.set("keep_unmapped", String::new());
            } else {
                draft.set("keep_unmapped", "true".to_string());
            }
            changed = true;
        }

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Leave from blank to fill a new column from default or NULL.",
        );
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "map-schema",
    verb: "map-schema",
    stage: Stage::Shape,
    icon: "schema",
    starts: &[Start::Cell, Start::Header(HeaderPart::Menu)],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "mapped",
        from: By::Nothing,
        with_by: false,
    },
};

/// `map-schema`'s slot.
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
            long_name: "map-schema".to_string(),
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
    fn begin_seeds_identity_mapping_json_and_omits_empty_optionals() {
        let cols = vec!["city".to_string(), "house_age".to_string()];
        let d = desc();
        let q = |s: &str| s.to_string();
        let draft = begin(&Begin {
            start: Start::Cell,
            table: Some("housing"),
            column: Some("city"),
            columns: &cols,
            facts: &[],
            description: &d,
            taken: &[],
            model: None,
            transforms: super::super::transforms(),
            quote: &q,
        })
        .expect("begins");
        let parsed = parse_mapping(draft.value("mapping").expect("mapping"));
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].to, "city");
        assert_eq!(parsed[0].from.as_deref(), Some("city"));
        assert_eq!(parsed[0].ty, None);
        assert!(!draft.value("mapping").unwrap().contains("\"type\""));
    }
}
