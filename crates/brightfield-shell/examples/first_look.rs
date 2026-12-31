//! Print what Brightfield makes of a data file before anyone touches it: the
//! type each column is shown as, the chart it gets, and the charts a new chart
//! starts from.
//!
//! ```sh
//! scripts/stage-finetype-bundle-for-source-run.sh
//! cargo run -p brightfield-shell --example first_look -- \
//!   --bundle target/debug/finetype some.csv other.parquet
//! ```
//!
//! Each file is opened by [`data_file::open_traced`], the call the window
//! makes, with the FineType bundle named by `--bundle`. The output is one JSON
//! object a line: a `column` line for each column, then a `chart` line for each
//! tile of the generated dashboard and each suggestion of the four-square, then
//! a `file` line. `docs/first-look.md` says how to read them.
//!
//! The records an open keeps beside Brightfield's settings go to a temporary
//! folder that is removed after, so no label or format a person has set for a
//! file changes what is printed, and nothing of theirs is written.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use brightfield_engine::profile::ColumnProfile;
use brightfield_engine::semantic::{SemanticType, TypeSourceSpec, ValueCheck};
use brightfield_shell::data_file::{self, OpenOptions};
use brightfield_shell::{column_mark, four_square, startup};
use serde_json::{json, Value};

fn main() -> ExitCode {
    let (bundle, files) = match arguments(std::env::args().skip(1)) {
        Ok(found) => found,
        Err(why) => {
            eprintln!("first_look: {why}\nusage: first_look --bundle DIR FILE...");
            return ExitCode::from(2);
        }
    };
    let settings = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(e) => {
            eprintln!("first_look: no temporary folder for the settings: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Before anything reads it, and while this is the only thread.
    std::env::set_var(startup::CONFIG_DIR_VAR, settings.path());

    let mut failed = false;
    for file in &files {
        match first_look(file, &bundle) {
            Ok(lines) => lines.iter().for_each(|line| println!("{line}")),
            Err(why) => {
                eprintln!("first_look: {}: {why}", file.display());
                failed = true;
            }
        }
    }
    // An open leaves the spec it generated in the system's temporary folder.
    data_file::remove_generated_specs();
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn arguments(mut args: impl Iterator<Item = String>) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let mut bundle = None;
    let mut files = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--bundle" {
            bundle = Some(PathBuf::from(args.next().ok_or("--bundle needs a folder")?));
        } else {
            files.push(PathBuf::from(arg));
        }
    }
    let bundle = bundle.ok_or("--bundle is required: without one no column has a type")?;
    if files.is_empty() {
        return Err("no file named".to_string());
    }
    Ok((bundle, files))
}

/// The lines for one file.
///
/// A file none of whose columns was typed is an error rather than a page of
/// plain storage types: the bundle did not load, which an open only warns of.
fn first_look(path: &Path, bundle: &Path) -> Result<Vec<Value>, String> {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let options = OpenOptions {
        type_source: Some(TypeSourceSpec::Bundle(bundle.to_path_buf())),
        ..OpenOptions::default()
    };
    let (opened, trace) = data_file::open_traced(&path.to_string_lossy(), &options)?;
    let protocol = &opened.protocol;
    // A struct column is typed, charted and listed by its fields.
    let profiles = ColumnProfile::expand_struct_fields(&protocol.profiles);
    let mut lines = Vec::new();
    let mut unanswered = Vec::new();

    for profile in &profiles {
        let facts = protocol.columns.iter().find(|f| f.column == profile.name);
        let (state, confidence, checked, failed, why) = match &profile.semantic {
            SemanticType::NotAsked => {
                unanswered.push(format!("{}: nobody was asked", profile.name));
                ("not asked", None, None, None, None)
            }
            SemanticType::Unanswered { reason } => {
                unanswered.push(format!("{}: {reason}", profile.name));
                ("unanswered", None, None, None, Some(reason.clone()))
            }
            SemanticType::Unlabelled => ("unlabelled", None, None, None, None),
            SemanticType::Labelled {
                confidence, check, ..
            } => match check {
                ValueCheck::Checked { checked, failed } => (
                    "labelled",
                    Some(*confidence),
                    Some(*checked),
                    Some(*failed),
                    None,
                ),
                _ => ("labelled", Some(*confidence), None, None, None),
            },
            SemanticType::Unusable {
                confidence,
                checked,
                failed,
                first_failure,
                ..
            } => (
                "dropped",
                Some(*confidence),
                Some(*checked),
                Some(*failed),
                first_failure.clone(),
            ),
        };
        let coordinate = facts.is_some_and(|f| f.coordinate);
        lines.push(json!({
            "line": "column",
            "file": file,
            "column": profile.name,
            "storage": profile.type_name,
            "label": profile.semantic.label(),
            "state": state,
            "confidence": confidence,
            "checked": checked,
            "failed": failed,
            "why": why,
            "shown": facts.map(|f| f.leaf.clone()),
            "colour": column_mark::kind_for_profile(profile, coordinate).map(|k| format!("{k:?}")),
            "tile": facts.and_then(|f| f.tile.clone()),
            "because": facts.map(|f| f.because.clone()),
            "non_null": profile.non_null,
            "nulls": profile.nulls,
            "distinct": profile.distinct,
            "example": profile.example,
            "min": profile.min,
            "max": profile.max,
        }));
    }
    if !profiles.is_empty() && unanswered.len() == profiles.len() {
        return Err(format!("no column was typed: {}", unanswered[0]));
    }

    for (place, tile) in opened.dashboard.plot_order().into_iter().enumerate() {
        let mut columns = vec![tile.column()];
        columns.extend(tile.paired_column());
        lines.push(json!({
            "line": "chart",
            "file": file,
            "from": "dashboard",
            "place": place + 1,
            "kind": tile.kind().to_string(),
            "columns": columns,
        }));
    }
    // No Protocol folder: a country map's cell says it would be greyed, and
    // the choice of charts is the same.
    let cells = four_square::suggestions(&protocol.profiles, &protocol.name, path, None);
    for (place, cell) in cells.iter().enumerate() {
        let (kind, columns) = match cell {
            four_square::Cell::Chart { kind, columns, .. } => (kind.to_string(), columns.clone()),
            four_square::Cell::Choropleth { offer } => {
                ("choropleth".to_string(), vec![offer.column.clone()])
            }
            four_square::Cell::Dashboard { .. } => ("dashboard".to_string(), Vec::new()),
            _ => ("none".to_string(), Vec::new()),
        };
        lines.push(json!({
            "line": "chart",
            "file": file,
            "from": "four-square",
            "place": place + 1,
            "kind": kind,
            "columns": columns,
            "says": cell.says(),
        }));
    }
    lines.push(json!({
        "line": "file",
        "file": file,
        "bytes": trace.bytes,
        "rows": protocol.columns.first().map(|f| f.rows),
        "columns": profiles.len(),
        "tiles": opened.dashboard.tiles().len(),
        "map": opened.dashboard.has_point_map(),
        "cast": protocol.casts.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        "read_into_memory": trace.materialised,
    }));
    Ok(lines)
}
