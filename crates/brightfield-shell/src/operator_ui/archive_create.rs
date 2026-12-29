//! Declarative window slot for `archive_create@1`: packs named files or
//! relative patterns from the Protocol's folder into a deterministic `.zip`,
//! `.tar`, `.tar.gz`, or `.tgz` archive.

use std::collections::BTreeMap;

use crate::destination_picker;

use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};

fn defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let stem = begin
        .protocol_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(slug_step_name)
        .unwrap_or_else(|| "archive".to_string());
    BTreeMap::from([(
        "dest".to_string(),
        serde_json::Value::String(destination_picker::default_destination(&stem, "zip", false)),
    )])
}

fn field_widget(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    match key {
        "dest" => destination_picker::operator_field(key, cx, ui, "zip", false),
        _ => false,
    }
}

/// The slugged name of `dest` without its archive extension: `release` for
/// `exports/release.zip`, `exports/release.tar`, `exports/release.tgz`, and
/// `exports/release.tar.gz`.
fn archive_stem(dest: &str) -> Option<String> {
    let dest = dest.trim();
    let stripped = if dest.to_ascii_lowercase().ends_with(".tar.gz") {
        &dest[..dest.len() - ".gz".len()]
    } else {
        dest
    };
    file_stem_slug(stripped)
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("dest")
        .and_then(serde_json::Value::as_str)
        .and_then(archive_stem)
        .map_or_else(
            || "pack_archive".to_string(),
            |stem| slug_step_name(&format!("pack_{stem}")),
        )
}

/// The `archive_create@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "archive_create",
    op_ref: "archive_create@1",
    verb: "op-archive-create",
    stage: Stage::Publish,
    icon: "package",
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
            long_name: "archive_create".to_string(),
            kind: "operator".to_string(),
            stage: "publish".to_string(),
            version: "1".to_string(),
            title: "Pack an archive".to_string(),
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

    fn begun(protocol_name: Option<&str>) -> OperatorDraft {
        let desc = empty_desc();
        let begin = OperatorBegin {
            table: None,
            column: None,
            columns: &[],
            facts: &[],
            taken: &[],
            protocol_name,
            protocol_dir: None,
            description: &desc,
        };
        let mut draft = OperatorDraft::empty(UI.op_name, UI.op_ref);
        draft.with = defaults(&begin);
        draft
    }

    #[test]
    fn fresh_draft_defaults_dest_and_waits_for_files() {
        let mut draft = begun(Some("Quarterly Bundle"));
        assert_eq!(
            draft.with.get("dest").and_then(serde_json::Value::as_str),
            Some("exports/quarterly_bundle.zip")
        );
        assert_eq!(step_name(&draft), "pack_quarterly_bundle");

        let incomplete = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("archive_create@1 is in arc's catalogue");
        assert!(!incomplete.valid, "files list is required before Keep");

        draft
            .with
            .insert("files".to_string(), serde_json::json!(["data/*.csv"]));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("archive_create@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }

    #[test]
    fn step_name_strips_single_and_double_archive_extensions() {
        let mut draft = begun(None);
        for (dest, expected) in [
            ("exports/release.zip", "pack_release"),
            ("exports/release.tar", "pack_release"),
            ("exports/release.tgz", "pack_release"),
            ("exports/Release.TAR.GZ", "pack_release"),
            ("exports/", "pack_archive"),
        ] {
            draft
                .with
                .insert("dest".to_string(), serde_json::json!(dest));
            assert_eq!(step_name(&draft), expected, "{dest}");
        }
    }
}
