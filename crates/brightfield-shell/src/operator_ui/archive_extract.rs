//! Declarative window slot for `archive_extract@1`: extracts the named or
//! matching members of a zip, tar or gzip archive into a folder of the
//! Protocol, so a later step reads the files inside.

use std::collections::BTreeMap;

use super::{
    file_stem_slug, slug_step_name, OperatorBegin, OperatorDraft, OperatorStart, OperatorUi, Stage,
};

/// The folder the members are extracted into until the reader names another.
pub const DEFAULT_DEST: &str = "raw/";

fn defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "dest".to_string(),
        serde_json::Value::String(DEFAULT_DEST.to_string()),
    )])
}

/// The slugged name of the archive without its packing: `sites` for
/// `sites.zip`, `sites.tar`, `sites.tgz` and `sites.tar.gz`.
fn archive_stem(archive: &str) -> Option<String> {
    let archive = archive.trim();
    let unzipped = if archive.to_ascii_lowercase().ends_with(".tar.gz") {
        &archive[..archive.len() - ".gz".len()]
    } else {
        archive
    };
    file_stem_slug(unzipped)
}

fn step_name(draft: &OperatorDraft) -> String {
    draft
        .with
        .get("archive")
        .and_then(serde_json::Value::as_str)
        .and_then(archive_stem)
        .map_or_else(
            || "unpack_archive".to_string(),
            |stem| slug_step_name(&format!("unpack_{stem}")),
        )
}

/// The `archive_extract@1` operator slot.
pub static UI: OperatorUi = OperatorUi {
    op_name: "archive_extract",
    op_ref: "archive_extract@1",
    verb: "op-archive-extract",
    stage: Stage::Connect,
    icon: "package",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults,
    field_widget: None,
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
            long_name: "archive_extract".to_string(),
            kind: "operator".to_string(),
            stage: "connect".to_string(),
            version: "1".to_string(),
            title: "Unpack an archive".to_string(),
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
    fn a_fresh_draft_extracts_into_raw_and_waits_for_an_archive() {
        let draft = begun();
        assert_eq!(
            draft.with.get("dest").and_then(serde_json::Value::as_str),
            Some("raw/")
        );
        assert_eq!(step_name(&draft), "unpack_archive");
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("archive_extract@1 is in arc's catalogue");
        assert!(!checked.valid, "a draft with no archive is not kept");
    }

    #[test]
    fn the_step_is_named_after_the_archive_without_its_packing() {
        let mut draft = begun();
        for (archive, name) in [
            ("raw/sites.zip", "unpack_sites"),
            ("raw/sites.tar", "unpack_sites"),
            ("raw/sites.tgz", "unpack_sites"),
            ("raw/Sites.TAR.GZ", "unpack_sites"),
            ("raw/access.log.gz", "unpack_access_log"),
            ("raw/", "unpack_archive"),
        ] {
            draft
                .with
                .insert("archive".to_string(), serde_json::json!(archive));
            assert_eq!(step_name(&draft), name, "{archive}");
        }
    }

    #[test]
    fn an_archive_and_a_pattern_pass_arcs_check() {
        let mut draft = begun();
        draft
            .with
            .insert("archive".to_string(), serde_json::json!("raw/sites.tar.gz"));
        let no_members = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("archive_extract@1 is in arc's catalogue");
        assert!(
            !no_members.valid,
            "arc asks for `members` or `pattern` before the step is kept"
        );
        draft
            .with
            .insert("pattern".to_string(), serde_json::json!("\\.csv$"));
        let checked = arc::spec::check_operator_with(UI.op_ref, &draft.with_object())
            .expect("archive_extract@1 is in arc's catalogue");
        assert!(checked.valid, "{:?}", checked.faults);
    }
}
