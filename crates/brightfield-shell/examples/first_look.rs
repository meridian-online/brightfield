//! Print what Brightfield makes of a data file before anyone touches it: the
//! type each column is shown as, the chart it gets, and the charts a new chart
//! starts from.
//!
//! ```sh
//! scripts/stage-finetype-bundle-for-source-run.sh
//! scripts/fetch-duckdb-cli.sh "$(rustc -vV | sed -n 's/^host: //p')" target/duckdb-cli
//! export ARC_DUCKDB_BIN="$PWD/target/duckdb-cli/duckdb"
//! cargo build -p brightfield-shell --bin brightfield-shell --example first_look
//! target/debug/examples/first_look --bundle target/debug/finetype some.csv
//! ```
//!
//! Each file is opened by [`data_file::open_any_with_type_source`], the way a
//! file chosen or dropped on the start screen is: a Protocol is made of it and
//! run, its raw table is typed, and the cast table is opened. `--shell` names
//! the Brightfield program that runs the Protocol's steps, and the one built
//! beside this example is used without it. The output is one JSON object a
//! line: a `column` line for each column, then a `chart` line for each tile of
//! the generated dashboard and each suggestion of the four-square, then a
//! `file` line. `docs/first-look.md` says how to read them.
//!
//! The Protocol, its database and history, and the records an open keeps beside
//! Brightfield's settings go to a temporary folder that is removed after, so
//! no setting of a person's changes what is printed and none is written.
//! Brightfield's caches are the person's own, as in the window.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use brightfield_engine::profile::{ColumnProfile, ProfileOutcome};
use brightfield_engine::semantic::{SemanticType, TypeSourceSpec, ValueCheck};
use brightfield_shell::data_file::{self, Opened};
use brightfield_shell::run::Runner;
use brightfield_shell::{column_mark, four_square, protocols_dir, startup};
use serde_json::{json, Value};

fn main() -> ExitCode {
    let Arguments {
        bundle,
        shell,
        files,
    } = match arguments(std::env::args().skip(1)) {
        Ok(found) => found,
        Err(why) => {
            eprintln!(
                "first_look: {why}\nusage: first_look --bundle DIR [--shell PROGRAM] FILE..."
            );
            return ExitCode::from(2);
        }
    };
    // Whole, since a step starts in the Protocol's folder.
    let Some(shell) = shell
        .or_else(built_beside_this)
        .filter(|p| p.is_file())
        .and_then(|p| std::path::absolute(p).ok())
    else {
        eprintln!("first_look: no brightfield-shell to run a Protocol with: build it or name it with --shell");
        return ExitCode::FAILURE;
    };
    let runner = Runner::at(shell);
    let work = match temporary_folders() {
        Ok(work) => work,
        Err(e) => {
            eprintln!("first_look: no temporary folder to work in: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut failed = false;
    for file in &files {
        match first_look(file, &bundle, &runner) {
            Ok(lines) => lines.iter().for_each(|line| println!("{line}")),
            Err(why) => {
                eprintln!("first_look: {}: {why}", file.display());
                failed = true;
            }
        }
    }
    // An open leaves the spec it generated in the system's temporary folder.
    data_file::remove_generated_specs();
    drop(work);
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

struct Arguments {
    bundle: PathBuf,
    shell: Option<PathBuf>,
    files: Vec<PathBuf>,
}

fn arguments(mut args: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut bundle = None;
    let mut shell = None;
    let mut files = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bundle" => bundle = Some(args.next().ok_or("--bundle needs a folder")?.into()),
            "--shell" => shell = Some(args.next().ok_or("--shell needs a program")?.into()),
            _ => files.push(PathBuf::from(arg)),
        }
    }
    let bundle = bundle.ok_or("--bundle is required: without one no column has a type")?;
    if files.is_empty() {
        return Err("no file named".to_string());
    }
    Ok(Arguments {
        bundle,
        shell,
        files,
    })
}

/// The `brightfield-shell` cargo put in the folder above this example's.
fn built_beside_this() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let name = format!("brightfield-shell{}", std::env::consts::EXE_SUFFIX);
    Some(exe.parent()?.parent()?.join(name))
}

/// A temporary folder for everything an open writes, and the variables that
/// send it there. Called before anything reads them, on the only thread.
fn temporary_folders() -> std::io::Result<tempfile::TempDir> {
    let work = tempfile::tempdir()?;
    for (variable, name) in [
        (startup::CONFIG_DIR_VAR, "config"),
        (protocols_dir::PROTOCOLS_DIR_VAR, "protocols"),
        ("ARCFORM_HISTORY_DIR", "history"),
        ("ARCFORM_DB_DIR", "db"),
    ] {
        let dir = work.path().join(name);
        std::fs::create_dir_all(&dir)?;
        std::env::set_var(variable, dir);
    }
    // An inherited model folder would be taken over the one in `--bundle`.
    std::env::remove_var("FINETYPE_MODEL_DIR");
    Ok(work)
}

/// What FineType said of a column and how its values fared.
fn reading(semantic: &SemanticType) -> Value {
    let (state, confidence, checked, failed, why) = match semantic {
        SemanticType::NotAsked => ("not asked", None, None, None, None),
        SemanticType::Unanswered { reason } => {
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
    json!({
        "label": semantic.label(),
        "state": state,
        "confidence": confidence,
        "checked": checked,
        "failed": failed,
        "why": why,
    })
}

/// The lines for one file.
///
/// A file none of whose columns was asked about is an error rather than a page
/// of plain storage types: the bundle did not load, which an open only warns of.
fn first_look(path: &Path, bundle: &Path, runner: &Runner) -> Result<Vec<Value>, String> {
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // The open runs in the Protocol's folder, where a relative path is lost.
    let path = &std::path::absolute(path).map_err(|e| e.to_string())?;
    let source = Some(TypeSourceSpec::Bundle(bundle.to_path_buf()));
    let (opened, own) = match data_file::open_any_with_type_source(path, runner, source)? {
        Opened::OneTable(opened, own) => (opened, own),
        Opened::Model(_) => return Err("holds several tables, and this reads one".to_string()),
    };
    // The labels are decided on the table as it was loaded, and those that
    // stand are given to the cast table the window opens.
    let raw = match own.profiles.first().map(|p| &p.outcome) {
        Some(ProfileOutcome::Profiled { columns, .. }) => {
            ColumnProfile::expand_struct_fields(columns)
        }
        Some(ProfileOutcome::Failed(why)) => return Err(why.clone()),
        _ => return Err("its table was not profiled".to_string()),
    };
    if !raw.is_empty()
        && raw
            .iter()
            .all(|p| matches!(p.semantic, SemanticType::NotAsked))
    {
        return Err("no column was typed: the FineType bundle did not load".to_string());
    }
    let protocol = &opened.protocol;
    // A struct column is typed, charted and listed by its fields.
    let profiles = ColumnProfile::expand_struct_fields(&protocol.profiles);
    let mut cast = Vec::new();
    let mut lines = Vec::new();

    for profile in &profiles {
        let facts = protocol.columns.iter().find(|f| f.column == profile.name);
        // A text column converted to a struct is listed by its fields, each
        // with the reading of the column they came from.
        let loaded = raw.iter().find(|p| p.name == profile.name).or_else(|| {
            let column = profile.struct_path.first()?;
            raw.iter().find(|p| &p.name == column)
        });
        if let Some(p) = loaded.filter(|p| p.type_name != profile.type_name) {
            if !cast.contains(&p.name) {
                cast.push(p.name.clone());
            }
        }
        let coordinate = facts.is_some_and(|f| f.coordinate);
        lines.push(json!({
            "line": "column",
            "file": file,
            "column": profile.name,
            "storage": profile.type_name,
            "loaded_as": loaded.map(|p| p.type_name.clone()),
            "loaded_non_null": loaded.map(|p| p.non_null),
            "loaded": loaded.map(|p| reading(&p.semantic)),
            "opened": reading(&profile.semantic),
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
        "bytes": std::fs::metadata(path).map(|m| m.len()).ok(),
        "rows": protocol.columns.first().map(|f| f.rows),
        "columns": profiles.len(),
        "tiles": opened.dashboard.tiles().len(),
        "map": opened.dashboard.has_point_map(),
        "cast": cast,
    }));
    Ok(lines)
}
