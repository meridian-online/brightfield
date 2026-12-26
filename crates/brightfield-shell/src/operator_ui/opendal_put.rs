//! Declarative window slot for `opendal_put@1`: copies an existing local file
//! inside the Protocol folder byte for byte to S3, Cloudflare R2, Google Cloud
//! Storage, Azure Blob, FTP, SFTP, or WebHDFS.
//!
//! Starts in the shared Destination modal on its Remote tab (`OperatorStart::RemoteDestination`)
//! so the analyst picks the remote destination and credential set first, and
//! stays editable in place with **Browse remote…**.

use std::collections::BTreeMap;

use brightfield_workbench::{chrome, Tone};
use meridian_design::semantic;

use crate::destination_picker;
use crate::operator_form::field_id;
use crate::protocol::{mono_font, ui_font};

use super::web_creds;
use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};

/// Maximum scroll height for Protocol asset quick-pick chips on `from`.
const ASSET_CHIPS_MAX_HEIGHT: f32 = 88.0;

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::new()
}

fn uri_file_stem(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let (_, path) = without_scheme.split_once('/')?;
    file_stem_slug(path)
}

fn step_name(draft: &OperatorDraft) -> String {
    let stem = draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .and_then(file_stem_slug)
        .or_else(|| {
            draft
                .with
                .get("to")
                .and_then(serde_json::Value::as_str)
                .and_then(uri_file_stem)
        });
    stem.map_or_else(
        || "send_file".to_string(),
        |s| slug_step_name(&format!("send_{s}")),
    )
}

fn draw_from_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("from")
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new(
            "Local file inside the Protocol folder to upload byte for byte on Run.",
        )
        .font(font.clone())
        .color(muted),
    );

    let mut text = cx
        .draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = text.clone();
    egui::TextEdit::singleline(&mut text)
        .id(field_id("from"))
        .font(code_font)
        .text_color(primary)
        .hint_text("exports/report.parquet")
        .desired_width(f32::INFINITY)
        .show(ui);
    if text != before {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            cx.draft.with.remove("from");
        } else {
            cx.draft.with.insert(
                "from".to_string(),
                serde_json::Value::String(trimmed.to_string()),
            );
        }
        cx.changed = true;
    }

    if !cx.assets.is_empty() {
        let current = cx
            .draft
            .with
            .get("from")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut chosen: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("opendal-put-from-assets")
            .max_height(ASSET_CHIPS_MAX_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for path in cx.assets {
                        let selected = current == *path;
                        if chrome::selectable_row(
                            ui,
                            selected,
                            egui::RichText::new(path).font(font.clone()),
                        )
                        .clicked()
                            && !selected
                        {
                            chosen = Some(path.clone());
                        }
                    }
                });
            });
        if let Some(path) = chosen {
            cx.draft
                .with
                .insert("from".to_string(), serde_json::Value::String(path));
            cx.changed = true;
        }
    }

    let written = cx
        .draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let options = destination_picker::operator_options("", false);
    cx.refused = destination_picker::refusal(written, options, cx.protocol_dir);

    if let Some(fault) = cx.fault {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
    }
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "from" => {
            draw_from_widget(cx, ui);
            true
        }
        "to" => destination_picker::operator_remote_field("to", cx, ui, false, false, None),
        "credential" => {
            web_creds::draw_store_credential_widget(cx, ui, "to", false);
            true
        }
        _ => false,
    }
}

static UI: OperatorUi = OperatorUi {
    op_name: "opendal_put",
    op_ref: "opendal_put@1",
    verb: "op-opendal-put",
    stage: Stage::Publish,
    icon: "upload",
    start: OperatorStart::RemoteDestination {
        uri_role: "to",
        allow_directory: false,
    },
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    name_rule: step_name,
    follow: None,
};

/// `opendal_put@1`'s slot.
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator_ui::GroupCandidate;
    use crate::secrets::GroupTemplate;

    #[test]
    fn step_name_follows_local_source_or_remote_destination() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        assert_eq!(step_name(&draft), "send_file");

        draft.with.insert(
            "to".to_string(),
            serde_json::json!("s3://published-bucket/exports/breweries.parquet"),
        );
        assert_eq!(step_name(&draft), "send_breweries");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("exports/quarterly-summary.csv"),
        );
        assert_eq!(step_name(&draft), "send_quarterly_summary");
    }

    #[test]
    fn s3_put_with_credential_group_validates_with_arc() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with.insert(
            "from".to_string(),
            serde_json::json!("exports/breweries.parquet"),
        );
        draft.with.insert(
            "to".to_string(),
            serde_json::json!("s3://published/breweries.parquet"),
        );
        let group = GroupCandidate {
            id: "g-r2".to_string(),
            label: "Publish S3".to_string(),
            template: GroupTemplate::S3R2,
            slots: vec!["key_id".to_string(), "secret".to_string()],
        };
        let mut picks = BTreeMap::new();
        web_creds::apply_store_credential_group(&mut draft, &mut picks, "s3", &group);
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("opendal_put checks");
        assert!(checked.valid, "{:?}", checked.faults);
        assert_eq!(picks.len(), 2);
    }

    #[test]
    fn slot_starts_in_remote_destination_modal_on_publish_stage() {
        assert_eq!(UI.stage, Stage::Publish);
        assert_eq!(
            UI.start,
            OperatorStart::RemoteDestination {
                uri_role: "to",
                allow_directory: false,
            }
        );
    }
}
