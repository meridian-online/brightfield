//! `write-file` in the window: write a table to a CSV, TSV, JSON, NDJSON or
//! Parquet file, picking the format from the file's ending.
//!
//! It starts from the command palette, the Publish ribbon tab, or the Data menu
//! via the shared Destination modal (`Start::DestinationModal`), previews the
//! rows to be written on the locked preview connection without creating files
//! or folders, keeps on Enter (`<table>_written`), saves through `arc`, and
//! edits saved steps in place via `Edit step`.

use meridian_design::spacing;

use super::form::{caption, choice_row, note, scroll_form};
use super::{Begin, By, Draft, FormCx, FormEvent, Keeps, NameRule, OperationUi, Stage, Start};
use crate::destination_picker::{draft_field, DestinationOptions};

/// What `write-file` may write: a single local or remote file.
const DESTINATION_OPTIONS: DestinationOptions = DestinationOptions {
    default_ext: "csv",
    allow_directory: false,
    allow_remote: true,
    inside_only: false,
};

const FORMAT_CHIPS: [(&str, &str); 5] = [
    ("csv", "CSV"),
    ("tsv", "TSV"),
    ("json", "JSON"),
    ("ndjson", "NDJSON"),
    ("parquet", "Parquet"),
];

/// Split `path`'s final name into its format ending (lower case, without dot)
/// and optional compression suffix (`"gzip"` or `"zstd"`), matching `arc`.
fn data_ending(path: &str) -> (String, Option<&'static str>) {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let (stem_and_ext, compression) = if let Some(rest) = name.strip_suffix(".gz") {
        (rest, Some("gzip"))
    } else if let Some(rest) = name.strip_suffix(".zst") {
        (rest, Some("zstd"))
    } else {
        (name.as_str(), None)
    };
    let ending = stem_and_ext
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_string())
        .unwrap_or_default();
    (ending, compression)
}

/// Which quick-format chip matches `path`'s current ending, if any.
fn active_chip(path: &str) -> &'static str {
    let (ending, compression) = data_ending(path);
    match ending.as_str() {
        "csv" => "csv",
        "tsv" => "tsv",
        "json" => "json",
        "ndjson" | "jsonl" => "ndjson",
        "parquet" if compression.is_none() => "parquet",
        _ => "",
    }
}

/// Rewrite the format extension on `path`'s final segment to `target_ext`,
/// keeping any folder prefix and keeping `.gz`/`.zst` for text formats while
/// dropping compression suffixes for Parquet (which `arc` refuses).
#[must_use]
fn replace_format_extension(path: &str, target_ext: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.ends_with(['/', '\\']) {
        return path.to_string();
    }
    let split_at = trimmed.rfind(['/', '\\']).map_or(0, |idx| idx + 1);
    let (prefix, name) = trimmed.split_at(split_at);
    let lower = name.to_ascii_lowercase();
    let (base_name, comp_suffix) = if lower.ends_with(".gz") {
        (&name[..name.len() - 3], Some(&name[name.len() - 3..]))
    } else if lower.ends_with(".zst") {
        (&name[..name.len() - 4], Some(&name[name.len() - 4..]))
    } else {
        (name, None)
    };
    let stem = match base_name.rfind('.') {
        Some(dot) if dot > 0 => &base_name[..dot],
        _ => base_name,
    };
    let keep_comp = if target_ext == "parquet" {
        None
    } else {
        comp_suffix
    };
    match keep_comp {
        Some(comp) => format!("{prefix}{stem}.{target_ext}{comp}"),
        None => format!("{prefix}{stem}.{target_ext}"),
    }
}

/// Plain-English description of the format `arc` will pick from `path`.
#[must_use]
fn detected_format_note(path: &str) -> String {
    let (ending, compression) = data_ending(path);
    let format = match ending.as_str() {
        "csv" => Some("CSV (with header)"),
        "tsv" => Some("TSV (tab-delimited, with header)"),
        "json" => Some("JSON array"),
        "ndjson" | "jsonl" => Some("JSON Lines (NDJSON)"),
        "parquet" if compression.is_none() => Some("Parquet"),
        _ => None,
    };
    match (format, compression) {
        (Some(label), Some(comp)) => format!("Format from file name: {label}, compressed ({comp})."),
        (Some(label), None) => format!("Format from file name: {label}."),
        (None, _) => {
            "Supported endings: .csv, .tsv, .json, .ndjson, .jsonl (optionally .gz or .zst), and .parquet."
                .to_string()
        }
    }
}

fn begin(b: &Begin<'_>) -> Result<Draft, String> {
    let Some(table) = b.table else {
        return Err("Write a file needs a table.".to_string());
    };
    let mut draft = Draft::empty("write-file");
    draft.on = Some(table.to_string());
    Ok(draft)
}

fn form(draft: &mut Draft, ui: &mut egui::Ui, cx: &FormCx<'_>) -> FormEvent {
    let mut browse = None;
    let mut changed = false;
    scroll_form(ui, "write-file-form", |ui| {
        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "DESTINATION");
        match draft_field(
            ui,
            draft,
            "path",
            false,
            DESTINATION_OPTIONS,
            cx.protocol_dir,
        ) {
            FormEvent::BrowseDestination(key, ask) => browse = Some((key, ask)),
            FormEvent::Changed => changed = true,
            _ => {}
        }

        ui.add_space(spacing::SPACE_4);
        caption(ui, cx, "FORMAT FROM FILE NAME");
        let current_path = draft.value("path").unwrap_or_default().to_string();
        if let Some(ext) = choice_row(ui, &FORMAT_CHIPS, active_chip(&current_path)) {
            let next = replace_format_extension(&current_path, ext);
            if next != current_path {
                draft.set("path", next);
                changed = true;
            }
        }
        let updated_path = draft.value("path").unwrap_or_default();
        note(ui, cx, &detected_format_note(updated_path));

        ui.add_space(spacing::SPACE_2);
        note(
            ui,
            cx,
            "Previews the rows to be written without creating the file; Run writes it.",
        );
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
    long_name: "write-file",
    verb: "write-file",
    stage: Stage::Publish,
    icon: "file",
    starts: &[Start::DestinationModal {
        default_ext: "csv",
        allow_directory: false,
        allow_remote: true,
    }],
    begin,
    keeps: Keeps::OnEnter,
    field: None,
    form: Some(form),
    name: NameRule {
        word: "written",
        from: By::Nothing,
        with_by: false,
    },
};

/// `write-file`'s slot.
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
            long_name: "write-file".to_string(),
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
    fn begin_sets_table_and_refuses_when_missing() {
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
        assert!(err.starts_with("Write a file"), "{err}");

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
        .expect("begins on a table");
        assert_eq!(draft.long_name, "write-file");
        assert_eq!(draft.on.as_deref(), Some("orders"));
    }

    #[test]
    fn replace_format_extension_preserves_folder_and_text_compression() {
        assert_eq!(
            replace_format_extension("exports/orders.csv", "parquet"),
            "exports/orders.parquet"
        );
        assert_eq!(
            replace_format_extension("exports/orders.csv.gz", "ndjson"),
            "exports/orders.ndjson.gz"
        );
        assert_eq!(
            replace_format_extension("exports/orders.csv.gz", "parquet"),
            "exports/orders.parquet"
        );
        assert_eq!(
            replace_format_extension("s3://bucket/out/orders.json.zst", "tsv"),
            "s3://bucket/out/orders.tsv.zst"
        );
        assert_eq!(
            replace_format_extension("exports/orders", "json"),
            "exports/orders.json"
        );
        assert_eq!(replace_format_extension("exports/", "csv"), "exports/");
    }

    #[test]
    fn detected_format_note_matches_arcs_endings() {
        assert!(detected_format_note("exports/a.csv").contains("CSV"));
        assert!(detected_format_note("exports/a.tsv.gz").contains("gzip"));
        assert!(detected_format_note("exports/a.json").contains("JSON array"));
        assert!(detected_format_note("exports/a.jsonl.zst").contains("zstd"));
        assert!(detected_format_note("exports/a.parquet").contains("Parquet"));
        assert!(detected_format_note("exports/a.parquet.gz").contains("Supported endings"));
        assert!(detected_format_note("exports/a.txt").contains("Supported endings"));
    }
}
