//! **The navigator rail's spine draws an opened file's names in full** at the
//! rail's default width, before the Protocol has run.
//!
//! Each step row keeps a timeline column and a duration once a step has a
//! timing to put in them. Before a run the empty columns took half of the
//! rail's row: the table `california_housing_sample` was drawn as
//! `californi…`. A spine with no timings draws no timeline column, file rows
//! drop their leading `./` prefix for display, and the navigator rail defaults
//! to 248pt so both the bundled start's and the baseline fixture's file and
//! table names read whole.
//!
//! Read off the frame's own text shapes, as cut, rather than off a document
//! field, because the claim is about what a person reads.

use std::path::PathBuf;

use brightfield_shell::design::Mode;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::{Boot, MeridianApp};

const MODES: [Mode; 2] = [Mode::Light, Mode::Dark];

/// Point the Protocols folder and the config directory at scratch folders of
/// this process's, so nothing is read from or written to the home directory.
fn hermetic() -> PathBuf {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("spine-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "protocols", "data"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        root
    })
    .clone()
}

/// A copy of the committed fixture `name` in a folder of this test's own,
/// named `mode`'s way so two tests never share one.
fn fixture(name: &str, mode: Mode) -> PathBuf {
    let committed = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name);
    let dir = hermetic().join("data").join(format!("{name}-{mode:?}"));
    std::fs::create_dir_all(&dir).expect("a fixture folder");
    let copy = dir.join(name);
    std::fs::copy(&committed, &copy).unwrap_or_else(|e| panic!("copy {name}: {e}"));
    copy
}

/// The text each spine row drew, by its label: every galley whose origin is
/// in the row's rect, as cut, joined.
fn spine_text(file: &str, mode: Mode) -> Vec<(SpineRole, String, String)> {
    let path = fixture(file, mode);
    let boot = Boot::data_file(path.to_str().expect("a utf-8 path"))
        .unwrap_or_else(|e| panic!("open {file}: {e}"));
    let mut app = MeridianApp::headless(boot, mode);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let mut shapes = Vec::new();
    for _ in 0..4 {
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        shapes = ctx.run_ui(raw, |ui| app.draw(ui)).shapes;
    }
    if app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        app.open_queue().ask_verb("cycle-spine-width");
        for _ in 0..4 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            shapes = ctx.run_ui(raw, |ui| app.draw(ui)).shapes;
        }
    }
    let mut texts = Vec::new();
    for clipped in &shapes {
        collect(&clipped.shape, &mut texts);
    }
    app.spine_rows()
        .iter()
        .map(|row| {
            let drawn: Vec<&str> = texts
                .iter()
                .filter(|(at, _)| row.rect.contains(*at))
                .map(|(_, s)| s.as_str())
                .collect();
            (row.role, row.label.clone(), drawn.join(" "))
        })
        .collect()
}

/// Every galley in `shape`, as drawn (an elided galley's rows end in `…`),
/// with where it was put.
fn collect(shape: &egui::epaint::Shape, into: &mut Vec<(egui::Pos2, String)>) {
    match shape {
        egui::epaint::Shape::Text(t) => {
            let drawn: String = t.galley.rows.iter().map(|r| r.text()).collect();
            into.push((t.pos, drawn));
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect(s, into);
            }
        }
        _ => {}
    }
}

/// The row identified by `label` drew `expected` whole (with no ellipsis).
fn reads_in_full(rows: &[(SpineRole, String, String)], label: &str, expected: &str, mode: Mode) {
    let (_, _, drawn) = rows
        .iter()
        .find(|(_, l, _)| l == label)
        .unwrap_or_else(|| panic!("{mode:?}: no spine row named {label:?}: {rows:?}"));
    assert_eq!(
        drawn, expected,
        "{mode:?}: the spine row for {label:?} drew {drawn:?} instead of {expected:?} at the rail's default width"
    );
}

/// The bundled start's file: both the file row (without `./`) and the table
/// row read whole.
#[test]
fn the_bundled_starts_file_and_table_read_in_full_before_a_run() {
    for mode in MODES {
        let rows = spine_text("california_housing.parquet", mode);
        reads_in_full(
            &rows,
            "./california_housing.parquet",
            "california_housing.parquet",
            mode,
        );
        reads_in_full(&rows, "california_housing", "california_housing", mode);
    }
}

/// The baseline's fixture: both the file row (without `./`) and the table row
/// read whole.
#[test]
fn the_baseline_fixtures_file_and_table_read_in_full_before_a_run() {
    for mode in MODES {
        let rows = spine_text("california_housing_sample.csv", mode);
        reads_in_full(
            &rows,
            "./california_housing_sample.csv",
            "california_housing_sample.csv",
            mode,
        );
        reads_in_full(
            &rows,
            "california_housing_sample",
            "california_housing_sample",
            mode,
        );
    }
}

/// After a timed run, file and table rows do not reserve an empty timeline
/// column, so short and medium input paths (such as `data/airports.csv`) and
/// table names still read in full at the rail's default 248pt width.
#[test]
fn file_and_table_rows_read_in_full_after_a_timed_run() {
    use brightfield_protocol::contract::{StepKind, StepState};
    use brightfield_protocol::contract_graph::{SeamStatus, StepView};
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::protocol::load_protocol_str;
    use std::collections::BTreeSet;

    let yaml = r"
name: airports_walk
steps:
  - name: load_airports
    sql: models/load_airports.sql
    depends_on: [data/airports.csv]
  - name: build_raw
    sql: models/build_raw.sql
    depends_on: [airports]
  - name: build_model
    sql: models/build_model.sql
    depends_on: [raw_models]
";
    let models = [
        (
            "models/load_airports.sql",
            "CREATE TABLE airports AS SELECT * FROM read_csv('data/airports.csv');",
        ),
        (
            "models/build_raw.sql",
            "CREATE TABLE raw_models AS SELECT * FROM airports;",
        ),
        (
            "models/build_model.sql",
            "CREATE TABLE model AS SELECT * FROM raw_models;",
        ),
    ];
    let make_boot = || {
        let mut inputs = load_protocol_str(yaml, &models).expect("protocol inputs");
        for (step, start, dur) in [
            ("load_airports", 0u64, 400u64),
            ("build_raw", 400, 700),
            ("build_model", 1_100, 900),
        ] {
            inputs.statuses.insert(step.to_string(), SeamStatus::Ok);
            inputs.steps.insert(
                step.to_string(),
                StepView {
                    name: step.to_string(),
                    label: step.to_string(),
                    kind: StepKind::Sql,
                    state: StepState::Success,
                    live_state: None,
                    skip_reason: None,
                    attempts: None,
                    max_attempts: None,
                    sql_text: None,
                    op: None,
                    gate: false,
                    start_ms: Some(start),
                    duration_ms: Some(dur),
                    reads: BTreeSet::new(),
                    place: 0,
                    writes: Default::default(),
                    check: None,
                    measure: None,
                    stage: None,
                    stage_authored: false,
                    group: None,
                    tags: Vec::new(),
                },
            );
        }
        Boot::protocol(inputs, Flow::Vertical, None)
    };

    for mode in MODES {
        let mut app = MeridianApp::headless(make_boot(), mode);
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            shapes = ctx.run_ui(raw, |ui| app.draw(ui)).shapes;
        }
        if app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            app.open_queue().ask_verb("cycle-spine-width");
            for _ in 0..4 {
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                shapes = ctx.run_ui(raw, |ui| app.draw(ui)).shapes;
            }
        }
        let mut texts = Vec::new();
        for clipped in &shapes {
            collect(&clipped.shape, &mut texts);
        }
        let rows: Vec<(SpineRole, String, String)> = app
            .spine_rows()
            .iter()
            .map(|row| {
                let drawn: Vec<&str> = texts
                    .iter()
                    .filter(|(at, _)| row.rect.contains(*at))
                    .map(|(_, s)| s.as_str())
                    .collect();
                (row.role, row.label.clone(), drawn.join(" "))
            })
            .collect();
        reads_in_full(&rows, "data/airports.csv", "data/airports.csv", mode);
        reads_in_full(&rows, "airports", "airports", mode);
        reads_in_full(&rows, "raw_models", "raw_models", mode);
        reads_in_full(&rows, "model", "model", mode);
    }
}
