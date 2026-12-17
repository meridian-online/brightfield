//! `read-columnar` in the window: read a Parquet, Avro, ORC, Arrow IPC, Delta
//! Lake, or Apache Iceberg file, directory, or glob into a table, asked in a
//! form in the inspector's Operation section.
//!
//! It starts from `ctrl-k` in the grid, from the Connect ribbon tab, from the
//! Protocol menu, or from the palette. Local files and globs for Parquet, Avro,
//! ORC, and Arrow IPC preview live on a fresh bounded connection with any
//! format extension (`avro`, `orc`, or `nanoarrow`) verified and loaded before
//! locking; Delta Lake and Apache Iceberg table scans, URLs, and `~` paths are
//! validated through arc and run on `Run`.

use meridian_design::spacing;

use super::form::{
    bool_toggle, caption, choice_row, note, scroll_form, stepped_int_field, text_field,
    SteppedIntField,
};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};

const FORMATS: [(&str, &str); 6] = [
    ("parquet", "Parquet"),
    ("avro", "Avro"),
    ("orc", "ORC"),
    ("arrow", "Arrow IPC"),
    ("delta", "Delta"),
    ("iceberg", "Iceberg"),
];

const TRI_BOOL_OPTIONS: [(&str, &str); 3] = [("", "auto"), ("true", "yes"), ("false", "no")];

/// The id of the form's `path` text field.
pub const PATH_FIELD: &str = "read-columnar-path";
/// The id of the form's `version` stepped integer field (Delta Lake).
pub const VERSION_FIELD: &str = "read-columnar-version";
/// The id of the form's `snapshot_id` stepped integer field (Apache Iceberg).
pub const SNAPSHOT_ID_FIELD: &str = "read-columnar-snapshot-id";
/// The id of the form's `timestamp` text field (Delta Lake and Apache Iceberg).
pub const TIMESTAMP_FIELD: &str = "read-columnar-timestamp";

fn active_format(draft: &Draft) -> &'static str {
    match draft.value("format").map(str::trim) {
        Some("avro") => "avro",
        Some("orc") => "orc",
        Some("arrow") => "arrow",
        Some("delta") => "delta",
        Some("iceberg") => "iceberg",
        _ => "parquet",
    }
}

fn path_hint(format: &str) -> &'static str {
    match format {
        "avro" => "./data.avro",
        "orc" => "./data.orc",
        "arrow" => "./data.arrow",
        "delta" => "./delta_table",
        "iceberg" => "./iceberg_table",
        _ => "./data.parquet",
    }
}

fn extension_note(format: &str) -> Option<&'static str> {
    match format {
        "avro" => Some("Uses the avro DuckDB extension (loaded before preview locks)."),
        "orc" => Some("Uses the orc DuckDB extension (loaded before preview locks)."),
        "arrow" => Some("Uses the nanoarrow DuckDB extension (loaded before preview locks)."),
        "delta" => Some("Uses the delta DuckDB extension (loaded before preview locks)."),
        "iceberg" => Some("Uses the iceberg DuckDB extension (loaded before preview locks)."),
        _ => None,
    }
}

/// Switch `format`, clearing every argument forbidden by the target format so
/// arc's format checks stay satisfied across format switches.
fn set_format(draft: &mut Draft, format: &'static str) {
    draft.set("format", format.to_string());
    match format {
        "orc" => {
            for key in [
                "filename",
                "hive_partitioning",
                "union_by_name",
                "file_row_number",
                "version",
                "timestamp",
                "snapshot_id",
                "allow_moved_paths",
            ] {
                draft.set(key, String::new());
            }
        }
        "parquet" => {
            for key in ["version", "timestamp", "snapshot_id", "allow_moved_paths"] {
                draft.set(key, String::new());
            }
        }
        "avro" | "arrow" => {
            for key in [
                "file_row_number",
                "version",
                "timestamp",
                "snapshot_id",
                "allow_moved_paths",
            ] {
                draft.set(key, String::new());
            }
        }
        "delta" => {
            for key in ["snapshot_id", "allow_moved_paths"] {
                draft.set(key, String::new());
            }
        }
        "iceberg" => {
            for key in ["file_row_number", "version"] {
                draft.set(key, String::new());
            }
        }
        _ => {}
    }
}

fn begin(_b: &Begin<'_>) -> Result<Draft, String> {
    let mut draft = Draft::empty("read-columnar");
    draft.set("format", "parquet".to_string());
    draft.focus = Some("path");
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut changed = false;
    scroll_form(ui, "read-columnar-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FORMAT");
        let format = active_format(draft);
        if let Some(chosen) = choice_row(ui, &FORMATS, format) {
            set_format(draft, chosen);
            changed = true;
        }
        let format = active_format(draft);
        if let Some(ext_note) = extension_note(format) {
            note(ui, cx, ext_note);
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FILE, FOLDER, OR GLOB");
        if let Some(next) = text_field(ui, draft, "path", PATH_FIELD, path_hint(format)) {
            draft.set("path", next);
            changed = true;
        }
        note(
            ui,
            cx,
            if matches!(format, "delta" | "iceberg") {
                "Delta Lake and Apache Iceberg table scans validate here and run on Run."
            } else {
                "Local files and globs preview live; URLs and ~ paths run on Run."
            },
        );

        if format != "orc" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "READER OPTIONS");
            let filename_on = draft.value("filename").map(str::trim) == Some("true");
            if let Some(next) = bool_toggle(ui, cx, "Include filename column", filename_on) {
                draft.set(
                    "filename",
                    if next {
                        "true".to_string()
                    } else {
                        String::new()
                    },
                );
                changed = true;
            }
            if matches!(format, "parquet" | "delta") {
                let row_num_on = draft.value("file_row_number").map(str::trim) == Some("true");
                if let Some(next) =
                    bool_toggle(ui, cx, "Include 0-based file_row_number column", row_num_on)
                {
                    draft.set(
                        "file_row_number",
                        if next {
                            "true".to_string()
                        } else {
                            String::new()
                        },
                    );
                    changed = true;
                }
            }

            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "HIVE PARTITIONING");
            let hive = draft
                .value("hive_partitioning")
                .map(str::trim)
                .unwrap_or_default();
            if let Some(choice) = choice_row(ui, &TRI_BOOL_OPTIONS, hive) {
                draft.set("hive_partitioning", choice.to_string());
                changed = true;
            }

            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "UNION BY NAME");
            let union = draft
                .value("union_by_name")
                .map(str::trim)
                .unwrap_or_default();
            if let Some(choice) = choice_row(ui, &TRI_BOOL_OPTIONS, union) {
                draft.set("union_by_name", choice.to_string());
                changed = true;
            }
        }

        if format == "delta" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TIME TRAVEL (OPTIONAL)");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "version",
                    id: VERSION_FIELD,
                    prefix: "Version",
                    suffix: "",
                    hint: "latest",
                    bounds: (0, i64::MAX),
                },
            ) {
                if !next.trim().is_empty() {
                    draft.set("timestamp", String::new());
                }
                draft.set("version", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "OR AS-OF TIMESTAMP (ISO-8601)");
            if let Some(next) = text_field(
                ui,
                draft,
                "timestamp",
                TIMESTAMP_FIELD,
                "e.g. 2026-01-15T12:00:00Z",
            ) {
                if !next.trim().is_empty() {
                    draft.set("version", String::new());
                }
                draft.set("timestamp", next);
                changed = true;
            }
        }

        if format == "iceberg" {
            ui.add_space(spacing::SPACE_4);
            caption(ui, cx, "TIME TRAVEL (OPTIONAL)");
            if let Some(next) = stepped_int_field(
                ui,
                cx,
                draft,
                &SteppedIntField {
                    key: "snapshot_id",
                    id: SNAPSHOT_ID_FIELD,
                    prefix: "Snapshot ID",
                    suffix: "",
                    hint: "latest",
                    bounds: (0, i64::MAX),
                },
            ) {
                if !next.trim().is_empty() {
                    draft.set("timestamp", String::new());
                }
                draft.set("snapshot_id", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "OR AS-OF TIMESTAMP (ISO-8601)");
            if let Some(next) = text_field(
                ui,
                draft,
                "timestamp",
                TIMESTAMP_FIELD,
                "e.g. 2026-01-15T12:00:00Z",
            ) {
                if !next.trim().is_empty() {
                    draft.set("snapshot_id", String::new());
                }
                draft.set("timestamp", next);
                changed = true;
            }
            ui.add_space(spacing::SPACE_2);
            caption(ui, cx, "ALLOW MOVED PATHS");
            let moved = draft
                .value("allow_moved_paths")
                .map(str::trim)
                .unwrap_or_default();
            if let Some(choice) = choice_row(ui, &TRI_BOOL_OPTIONS, moved) {
                draft.set("allow_moved_paths", choice.to_string());
                changed = true;
            }
        }
    });
    if changed {
        FormEvent::Changed
    } else {
        FormEvent::None
    }
}

static UI: OperationUi = OperationUi {
    long_name: "read-columnar",
    verb: "read-columnar",
    stage: Stage::Connect,
    icon: "table",
    starts: &[Start::Cell],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "columnar",
        from: By::Name("format"),
        with_by: false,
    },
};

/// `read-columnar`'s slot.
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
            long_name: "read-columnar".to_string(),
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
    fn begin_defaults_to_parquet_with_path_focus() {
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
        .expect("begins");
        assert_eq!(draft.long_name, "read-columnar");
        assert_eq!(draft.on, None);
        assert_eq!(draft.value("format"), Some("parquet"));
        assert_eq!(draft.focus, Some("path"));
    }

    #[test]
    fn format_switches_clear_format_forbidden_arguments() {
        let mut draft = Draft::empty("read-columnar");
        draft.set("path", "data/tbl".to_string());
        draft.set("format", "delta".to_string());
        draft.set("filename", "true".to_string());
        draft.set("hive_partitioning", "true".to_string());
        draft.set("union_by_name", "true".to_string());
        draft.set("file_row_number", "true".to_string());
        draft.set("version", "3".to_string());

        // Switching to iceberg drops delta-only `version` and `file_row_number`.
        set_format(&mut draft, "iceberg");
        assert_eq!(draft.value("format"), Some("iceberg"));
        assert_eq!(draft.value("version"), Some(""));
        assert_eq!(draft.value("file_row_number"), Some(""));
        assert_eq!(draft.value("filename"), Some("true"));

        draft.set("snapshot_id", "42".to_string());
        draft.set("allow_moved_paths", "true".to_string());
        draft.set("timestamp", "2026-01-15T12:00:00Z".to_string());

        // Switching to avro clears iceberg time travel and moved paths.
        set_format(&mut draft, "avro");
        assert_eq!(draft.value("snapshot_id"), Some(""));
        assert_eq!(draft.value("allow_moved_paths"), Some(""));
        assert_eq!(draft.value("timestamp"), Some(""));
        assert_eq!(draft.value("filename"), Some("true"));

        // Switching to orc clears all reader options refused on orc.
        set_format(&mut draft, "orc");
        assert_eq!(draft.value("filename"), Some(""));
        assert_eq!(draft.value("hive_partitioning"), Some(""));
        assert_eq!(draft.value("union_by_name"), Some(""));
        assert_eq!(draft.value("file_row_number"), Some(""));
        assert_eq!(draft.value("path"), Some("data/tbl"));
    }
}
