//! Declarative window slot for `opendal_fetch@1`: copies a file from S3,
//! Cloudflare R2, Google Cloud Storage, Azure Blob, FTP, SFTP, WebHDFS, or
//! HTTP/HTTPS into the Protocol folder, with remote storage browsing, saved
//! Keychain credential sets, and HTTP-only headers.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::web_creds;
use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};

/// Default destination inside the Protocol folder until the analyst names one.
pub const DEFAULT_TO: &str = "raw/fetched";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "to".to_string(),
        serde_json::Value::String(DEFAULT_TO.to_string()),
    )])
}

/// Extract a slugged file stem from the path component of a remote URI,
/// ignoring query strings, fragments, and host-only addresses.
fn uri_file_stem(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let without_scheme = trimmed.split_once("://").map_or(trimmed, |(_, rest)| rest);
    let before_query = without_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(without_scheme);
    let (_, path) = before_query.split_once('/')?;
    file_stem_slug(path)
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .and_then(uri_file_stem)
        .map_or_else(
            || "fetch_store".to_string(),
            |stem| slug_step_name(&format!("fetch_{stem}")),
        )
}

/// Whether `headers` or `headers_env` should be shown for the current draft:
/// for HTTP/HTTPS addresses, or when a value or validation fault is already
/// present (`http_headers_visibility_tracks_uri_scheme_and_existing_values`).
#[must_use]
pub fn show_http_headers(
    draft: &OperatorDraft,
    key: &str,
    has_fault: bool,
    has_nested_faults: bool,
) -> bool {
    let is_http = draft
        .with
        .get("from")
        .and_then(serde_json::Value::as_str)
        .is_some_and(destination_picker::is_http_address);
    is_http || draft.with.contains_key(key) || has_fault || has_nested_faults
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "from" => destination_picker::operator_remote_field(
            "from",
            cx,
            ui,
            false,
            false,
            Some(destination_picker::SOURCE_TITLE),
        ),
        "to" => destination_picker::operator_field("to", cx, ui, "", false),
        "credential" => {
            web_creds::draw_store_credential_widget(cx, ui, "from", true);
            true
        }
        "headers" => {
            // Hide `headers` on non-HTTP schemes unless already populated or faulted;
            // when visible, delegate to the generic string-map widget.
            !show_http_headers(
                cx.draft,
                "headers",
                cx.fault.is_some(),
                !cx.nested_faults.is_empty(),
            )
        }
        "headers_env" => {
            if show_http_headers(
                cx.draft,
                "headers_env",
                cx.fault.is_some(),
                !cx.nested_faults.is_empty(),
            ) {
                web_creds::draw_headers_env_widget(cx, ui);
            }
            true
        }
        _ => false,
    }
}

static UI: OperatorUi = OperatorUi {
    op_name: "opendal_fetch",
    op_ref: "opendal_fetch@1",
    verb: "op-opendal-fetch",
    stage: Stage::Connect,
    icon: "cloud",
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

/// `opendal_fetch@1`'s slot.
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
    fn defaults_and_step_name_follow_remote_uri() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        assert_eq!(step_name(&draft), "fetch_store");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://analytics-bucket/raw/2026/orders.parquet"),
        );
        assert_eq!(step_name(&draft), "fetch_orders");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("sftp://files.example.org/exports/daily-rates.csv"),
        );
        assert_eq!(step_name(&draft), "fetch_daily_rates");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("https://example.org/data/prices.json?v=2"),
        );
        assert_eq!(step_name(&draft), "fetch_prices");

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://bucket-only-no-path"),
        );
        assert_eq!(step_name(&draft), "fetch_store");
    }

    #[test]
    fn s3_fetch_with_credential_group_validates_with_arc() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://warehouse/raw/events.parquet"),
        );
        draft
            .with
            .insert("to".to_string(), serde_json::json!("raw/events.parquet"));
        let group = GroupCandidate {
            id: "g-s3".to_string(),
            label: "Warehouse S3".to_string(),
            template: GroupTemplate::S3R2,
            slots: vec![
                "key_id".to_string(),
                "secret".to_string(),
                "region".to_string(),
            ],
        };
        let mut picks = BTreeMap::new();
        web_creds::apply_store_credential_group(&mut draft, &mut picks, "s3", &group);
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("opendal_fetch checks");
        assert!(checked.valid, "{:?}", checked.faults);
        assert_eq!(picks.len(), 3);
    }

    #[test]
    fn http_headers_visibility_tracks_uri_scheme_and_existing_values() {
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://bucket/data.csv"),
        );
        assert!(!show_http_headers(&draft, "headers", false, false));
        assert!(!show_http_headers(&draft, "headers_env", false, false));
        assert!(show_http_headers(&draft, "headers_env", true, false));
        assert!(show_http_headers(&draft, "headers_env", false, true));

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("https://example.org/data.csv"),
        );
        assert!(show_http_headers(&draft, "headers", false, false));
        assert!(show_http_headers(&draft, "headers_env", false, false));

        draft.with.insert(
            "from".to_string(),
            serde_json::json!("s3://bucket/data.csv"),
        );
        draft.with.insert(
            "headers_env".to_string(),
            serde_json::json!({ "Authorization": "API_TOKEN" }),
        );
        assert!(show_http_headers(&draft, "headers_env", false, false));
    }
}
