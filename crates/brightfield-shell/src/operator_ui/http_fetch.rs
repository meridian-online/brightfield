//! Declarative window slot for `http_fetch@1`: downloads a file over HTTP or
//! HTTPS, or sends a POST/PUT/PATCH request with a body and keeps the reply
//! inside the Protocol folder.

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

/// Default destination inside the Protocol folder until the analyst names one.
pub const DEFAULT_OUT: &str = "raw/response";

/// HTTP request methods accepted by `http_fetch@1`.
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH"];

/// Maximum height of the multiline request-body editor so lower controls stay reachable.
const BODY_AREA_MAX_HEIGHT: f32 = 140.0;

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "out".to_string(),
        serde_json::Value::String(DEFAULT_OUT.to_string()),
    )])
}

/// Extract a slugged stem from the path of `url`, stripping query and fragment.
fn url_stem(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let before_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    // Skip host-only URLs without a path segment.
    let (_, path) = before_query.split_once('/')?;
    file_stem_slug(path)
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("url")
        .and_then(serde_json::Value::as_str)
        .and_then(url_stem)
        .map_or_else(
            || "fetch_http".to_string(),
            |stem| slug_step_name(&format!("fetch_{stem}")),
        )
}

fn active_method(draft: &OperatorDraft) -> &str {
    draft
        .with
        .get("method")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("GET")
}

/// Set the HTTP method on `draft`, clearing `body` and `body_file` when
/// returning to `GET` (since `arc` forbids a request body on `GET`) and
/// omitting `method` when `GET` to stay at arc's default.
pub fn set_method(draft: &mut OperatorDraft, method: &str) {
    if method == "GET" {
        draft.with.remove("method");
        draft.with.remove("body");
        draft.with.remove("body_file");
    } else {
        draft.with.insert(
            "method".to_string(),
            serde_json::Value::String(method.to_string()),
        );
    }
}

fn draw_method_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("method")
            .font(font.clone())
            .color(primary),
    );
    let current = active_method(cx.draft).to_string();
    let mut picked: Option<&str> = None;
    ui.horizontal_wrapped(|ui| {
        for &m in METHODS {
            let selected = current == m;
            if chrome::selectable_row(ui, selected, egui::RichText::new(m).font(font.clone()))
                .clicked()
                && !selected
            {
                picked = Some(m);
            }
        }
    });
    if let Some(next) = picked {
        set_method(cx.draft, next);
        cx.changed = true;
    }
    if active_method(cx.draft) != "GET" {
        ui.label(
            egui::RichText::new(
                "Sends the request on Run without the shared fetch cache, and fails on redirects.",
            )
            .font(font.clone())
            .color(muted),
        );
    }
    if let Some(fault) = cx.fault {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
    }
}

fn draw_body_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("body (inline request text)")
            .font(font.clone())
            .color(primary),
    );
    ui.label(
        egui::RichText::new(
            "Sent verbatim (JSON, form, SOAP, or XML-RPC). Set Content-Type in headers; keep secrets in headers_env.",
        )
        .font(font.clone())
        .color(muted),
    );

    let mut text = cx
        .draft
        .with
        .get("body")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = text.clone();
    let id = field_id("body");
    cx.multiline_ids.push(id);
    egui::ScrollArea::vertical()
        .id_salt("http-fetch-body-scroll")
        .max_height(BODY_AREA_MAX_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::TextEdit::multiline(&mut text)
                .id(id)
                .font(code_font)
                .text_color(primary)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .hint_text("{\"query\": \"...\"}")
                .show(ui);
        });
    if text != before {
        if text.is_empty() {
            cx.draft.with.remove("body");
        } else {
            cx.draft
                .with
                .insert("body".to_string(), serde_json::Value::String(text));
            // Enforce x-at-most-one-of with `body_file`.
            cx.draft.with.remove("body_file");
        }
        cx.changed = true;
    }
    if let Some(fault) = cx.fault {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
    }
}

fn draw_body_file_widget(cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) {
    let sem = semantic(cx.mode.is_dark());
    let font = ui_font();
    let code_font = mono_font();
    let primary = chrome::colour(sem.text.primary);
    let muted = chrome::colour(sem.text.muted);
    let critical = chrome::tone_colour(Tone::Critical, cx.mode);

    ui.label(
        egui::RichText::new("body_file (file inside Protocol folder)")
            .font(font.clone())
            .color(primary),
    );
    let mut text = cx
        .draft
        .with
        .get("body_file")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before = text.clone();
    egui::TextEdit::singleline(&mut text)
        .id(field_id("body_file"))
        .font(code_font)
        .text_color(primary)
        .desired_width(f32::INFINITY)
        .hint_text("requests/payload.xml")
        .show(ui);
    if !cx.assets.is_empty() {
        let mut pick: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            for asset in cx.assets.iter().take(6) {
                let selected = text == *asset;
                if chrome::selectable_row(
                    ui,
                    selected,
                    egui::RichText::new(asset).font(font.clone()),
                )
                .clicked()
                {
                    pick = Some(asset.clone());
                }
            }
        });
        if let Some(asset) = pick {
            text = asset;
        }
    }
    if text != before {
        if text.trim().is_empty() {
            cx.draft.with.remove("body_file");
        } else {
            cx.draft
                .with
                .insert("body_file".to_string(), serde_json::Value::String(text));
            // Enforce x-at-most-one-of with `body`.
            cx.draft.with.remove("body");
        }
        cx.changed = true;
    } else if text.is_empty() {
        ui.label(
            egui::RichText::new("Alternative to inline body; mutually exclusive with body.")
                .font(font.clone())
                .color(muted),
        );
    }
    if let Some(fault) = cx.fault {
        ui.label(egui::RichText::new(fault).font(font).color(critical));
    }
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "out" => destination_picker::operator_field("out", cx, ui, "", false),
        "method" => {
            draw_method_widget(cx, ui);
            true
        }
        "body" => {
            if active_method(cx.draft) == "GET"
                && !cx.draft.with.contains_key("body")
                && cx.fault.is_none()
            {
                return true;
            }
            draw_body_widget(cx, ui);
            true
        }
        "body_file" => {
            if active_method(cx.draft) == "GET"
                && !cx.draft.with.contains_key("body_file")
                && cx.fault.is_none()
            {
                return true;
            }
            draw_body_file_widget(cx, ui);
            true
        }
        "headers_env" => {
            web_creds::draw_headers_env_widget(cx, ui);
            true
        }
        _ => false,
    }
}

/// The `http_fetch@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "http_fetch",
    op_ref: "http_fetch@1",
    verb: "op-http-fetch",
    stage: Stage::Connect,
    icon: "world-www",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: Some(field_widget),
    check: None,
    full_edition: false,
    name_rule: step_name,
    follow: None,
    notes: None,
};

/// Slot reader registered in [`super::OPERATORS`].
#[must_use]
pub fn slot() -> Option<&'static OperatorUi> {
    Some(&UI)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::OperatorDescription;

    fn empty_desc() -> OperatorDescription {
        OperatorDescription {
            long_name: "http_fetch".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Fetch a file over HTTP".to_string(),
            sentence: String::new(),
            aliases: Vec::new(),
            summary: String::new(),
            example: String::new(),
            reads: Vec::new(),
            writes: Vec::new(),
            with_schema: serde_json::json!({}),
            wraps: Vec::new(),
        }
    }

    fn begun() -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name: None,
            protocol_dir: None,
            description: &desc,
        };
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with = defaults(&begin);
        draft
    }

    #[test]
    fn get_and_post_drafts_pass_arcs_check_and_switching_to_get_clears_body() {
        let mut draft = begun();
        assert_eq!(step_name(&draft), "fetch_http");
        assert!(
            !arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
                .expect("http_fetch checks")
                .valid
        );

        draft.with.insert(
            "url".to_string(),
            serde_json::json!("https://example.org/data/prices.csv?v=2"),
        );
        assert_eq!(step_name(&draft), "fetch_prices");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("http_fetch checks");
        assert!(checked.valid, "{:?}", checked.faults);

        // POST with inline body and secret header passes check_operator_with.
        set_method(&mut draft, "POST");
        draft.with.insert(
            "body".to_string(),
            serde_json::json!("{\"region\":\"east\"}"),
        );
        draft.with.insert(
            "headers_env".to_string(),
            serde_json::json!({
                "Authorization": { "env": "API_TOKEN", "prefix": "Bearer " }
            }),
        );
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("http_fetch POST checks");
        assert!(checked.valid, "{:?}", checked.faults);

        // Switching back to GET clears body and body_file so GET stays valid.
        set_method(&mut draft, "GET");
        assert!(!draft.with.contains_key("method"));
        assert!(!draft.with.contains_key("body"));
        assert!(!draft.with.contains_key("body_file"));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("http_fetch GET checks");
        assert!(checked.valid, "{:?}", checked.faults);
    }
}
