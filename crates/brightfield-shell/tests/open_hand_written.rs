//! End-to-end checks for opening hand-written Protocols through arc's reading.
//!
//! Every test opens committed fixtures from `tests/data/hand-written/` through
//! `MeridianApp::open_protocol_path` (the same entry point `tests/door_tree.rs`
//! exercises) with process-wide config and Protocols directories isolated under
//! a scratch root behind a mutex.

use crate::support::agent_protocol;
use crate::support::hand_written;
use crate::support::harness::runner;
use crate::support::http_stub;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{SpineRole, OFFLINE_VAR};
use brightfield_shell::run::{self, Runner, ENGINE_ENV, RUNNER_ENV};
use brightfield_shell::spine::SpineState;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};
use meridian_egui::Severity;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root =
            std::env::temp_dir().join(format!("bf-open-hand-written-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("a scratch root");
        root
    })
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[must_use = "the environment isolation guard must live for the whole test"]
fn isolate(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = scratch().join(test);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("config")).expect("a config folder");
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::remove_var(OFFLINE_VAR);
    (held, root)
}

struct EnvRestore {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvRestore {
    fn set(key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> Self {
        let prev = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, prev }
    }
}

impl Drop for EnvRestore {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn new() -> Self {
        Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            time: 0.0,
        }
    }

    fn run(&mut self) {
        self.run_with(Vec::new());
    }

    fn run_with(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run_with(vec![
            egui::Event::PointerMoved(at),
            button(true),
            button(false),
        ]);
        self.settle();
    }

    /// Put the grid of `table` on the canvas, by a click on its asset row.
    fn show_grid_of(&mut self, table: &str) {
        let rows = self.app.spine_rows().to_vec();
        let labels = || -> Vec<String> {
            rows.iter()
                .map(|r| format!("{:?} {}", r.role, r.label))
                .collect()
        };
        let asset = rows
            .iter()
            .find(|row| row.role == SpineRole::Asset && row.label == table)
            .unwrap_or_else(|| panic!("no asset row {table}: {:?}", labels()));
        self.click(asset.rect.center());
    }

    /// The label of the table whose rows the window holds.
    fn held_table(&self) -> Option<String> {
        let model = self.app.protocol_model();
        model
            .table()
            .and_then(|id| model.label_of(id))
            .map(str::to_string)
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run();
        }
    }

    fn open_protocol(&mut self, dir: &Path) {
        let ctx = self.ctx.clone();
        let spec = dir.join(arc::spec::MANIFEST_FILENAME);
        self.app.open_protocol_path(&ctx, &spec.to_string_lossy());
        self.settle();
    }

    fn error_banners(&self) -> Vec<String> {
        self.app
            .notifications()
            .iter()
            .filter(|n| n.severity == Severity::Error)
            .map(|n| n.body.clone().unwrap_or_else(|| n.title.clone()))
            .collect()
    }

    fn all_banners(&self) -> Vec<String> {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{:?} {}: {:?}", n.severity, n.title, n.body))
            .collect()
    }
}

fn spine_step_names(win: &Window) -> Vec<String> {
    let mut steps: Vec<String> = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .filter_map(|row| row.step_id().map(str::to_string))
        .collect();
    steps.dedup();
    steps
}

fn spine_step_set(win: &Window) -> std::collections::BTreeSet<String> {
    spine_step_names(win).into_iter().collect()
}

fn spine_step_states(win: &Window) -> BTreeMap<String, Option<SpineState>> {
    win.app
        .protocol_model()
        .spine()
        .into_iter()
        .filter_map(|row| row.step_id().map(|s| (s.to_string(), row.state)))
        .collect()
}

fn snapshot_folder(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("read directory") {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("relative path")
                    .to_path_buf();
                let bytes = std::fs::read(&path).expect("read file");
                out.insert(rel, bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn run_pinned_arc(dir: &Path, db_dir: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_brightfield-shell"));
    cmd.env(RUNNER_ENV, "1")
        .env("ARCFORM_DB_DIR", db_dir)
        .current_dir(dir)
        .args(args);
    if std::env::var_os(ENGINE_ENV).is_none() {
        let pinned = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/duckdb-cli/duckdb");
        if pinned.is_file() {
            cmd.env(ENGINE_ENV, pinned);
        }
    }
    cmd.output().expect("run pinned arc child")
}

#[test]
fn every_standard_shape_opens() {
    let (_held, _root) = isolate("every_standard_shape_opens");
    for &shape in hand_written::STANDARD_SHAPES {
        let dir = hand_written::fixture(shape);
        trust::Store::current()
            .trust(dir.path())
            .expect("trust fixture");
        let manifest = arc::spec::Manifest::load(dir.path())
            .unwrap_or_else(|e| panic!("Manifest::load failed for '{shape}': {e}"));
        let expected_steps: Vec<String> = manifest
            .top_level_steps()
            .iter()
            .map(|s| s.name.clone())
            .collect();

        let mut win = Window::new();
        win.settle();
        win.open_protocol(dir.path());

        assert!(
            !win.app.front_door_is_live(),
            "shape '{shape}' did not leave the front door; banners: {:?}",
            win.error_banners()
        );
        assert!(
            win.error_banners().is_empty(),
            "shape '{shape}' raised an error banner: {:?}",
            win.error_banners()
        );
        assert!(
            win.app.restricted().is_none(),
            "trusted shape '{shape}' opened restricted"
        );
        assert!(
            win.app.protocol_model().reading().is_some(),
            "shape '{shape}' did not open through arc's reading"
        );
        assert_eq!(
            spine_step_set(&win),
            expected_steps.into_iter().collect(),
            "spine for '{shape}' did not list every manifest step"
        );
    }
}

#[test]
fn a_refused_protocol_shows_arcs_words() {
    let (_held, _root) = isolate("a_refused_protocol_shows_arcs_words");
    let dir = hand_written::fixture(hand_written::REFUSED);
    let expected = arc::spec::read_protocol(
        dir.path(),
        &arc::spec::ReadOptions {
            duckdb: run::reading_duckdb(),
        },
    )
    .expect_err("refused fixture must be rejected by arc")
    .to_string();

    // Untrusted (restricted route) also shows arc's words.
    let mut untrusted = Window::new();
    untrusted.settle();
    untrusted.open_protocol(dir.path());
    let untrusted_errors = untrusted.error_banners();
    assert_eq!(
        untrusted_errors,
        vec![expected.clone()],
        "untrusted refusal must carry arc's exact words"
    );
    assert!(
        !untrusted_errors[0].contains(OFFLINE_VAR),
        "refusal must never name {OFFLINE_VAR}: {}",
        untrusted_errors[0]
    );

    // Trusted route shows arc's words too.
    trust::Store::current()
        .trust(dir.path())
        .expect("trust refused fixture");
    let mut trusted = Window::new();
    trusted.settle();
    trusted.open_protocol(dir.path());
    let trusted_errors = trusted.error_banners();
    assert_eq!(
        trusted_errors,
        vec![expected],
        "trusted refusal must carry arc's exact words"
    );
    assert!(
        !trusted_errors[0].contains(OFFLINE_VAR),
        "refusal must never name {OFFLINE_VAR}: {}",
        trusted_errors[0]
    );
}

#[test]
fn opening_runs_nothing() {
    let (_held, _root) = isolate("opening_runs_nothing");
    for &shape in hand_written::ALL_SHAPES {
        let dir = hand_written::fixture(shape);
        let before = snapshot_folder(dir.path());
        trust::Store::current()
            .trust(dir.path())
            .expect("trust fixture");

        let mut win = Window::new();
        win.settle();
        win.open_protocol(dir.path());

        let after = snapshot_folder(dir.path());
        assert_eq!(
            after, before,
            "opening '{shape}' must not write or alter any file in the Protocol folder"
        );
    }
}

#[test]
fn a_hand_written_protocol_opens_when_no_duckdb_is_reachable() {
    let (_held, root) = isolate("no_duckdb_reachable");
    let missing_duckdb = root.join("no-such-duckdb");
    let _restore = EnvRestore::set(ENGINE_ENV, &missing_duckdb);

    let dir = hand_written::fixture("several_statements");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust several_statements");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(
        win.error_banners().is_empty(),
        "opening without DuckDB raised an error: {:?}",
        win.error_banners()
    );
    let reading = win
        .app
        .protocol_model()
        .reading()
        .expect("opened through arc's reading");
    let sql_readers: Vec<&str> = reading
        .steps
        .iter()
        .flat_map(|s| s.statements.iter())
        .map(|stmt| stmt.read_by.as_str())
        .collect();
    assert!(
        !sql_readers.is_empty() && sql_readers.iter().all(|r| *r == "sqlparser"),
        "expected arc's sqlparser-rs fallback reading, got {sql_readers:?}"
    );

    let graph = win.app.protocol_model().displayed_graph();
    assert!(graph.nodes.values().any(|n| n.label == "customers"));
    assert!(graph.nodes.values().any(|n| n.label == "orders"));
    assert!(graph.nodes.values().any(|n| n.label == "order_summary"));
}

#[test]
fn a_hand_written_protocol_that_has_run_shows_its_newest_run() {
    let (_held, _root) = isolate("shows_its_newest_run");
    let dir = hand_written::fixture("create_then_upsert");
    let db = tempfile::TempDir::new().expect("temp db dir");
    let out = run_pinned_arc(dir.path(), db.path(), &["run"]);
    assert!(
        out.status.success(),
        "pinned arc run failed on create_then_upsert:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(
        win.error_banners().is_empty(),
        "unexpected error banners: {:?}",
        win.error_banners()
    );
    let step_states = spine_step_states(&win);
    assert_eq!(
        step_states,
        BTreeMap::from([
            ("create_orders".to_string(), Some(SpineState::Ok)),
            ("upsert_orders".to_string(), Some(SpineState::Ok)),
        ]),
        "expected both steps to carry their ran state on the spine"
    );
}

#[test]
fn the_restricted_route_reads_through_arc() {
    let (_held, _root) = isolate("restricted_route_reads_through_arc");
    let dir = hand_written::fixture("create_then_upsert");

    let mut restricted_win = Window::new();
    restricted_win.settle();
    restricted_win.open_protocol(dir.path());
    assert!(
        restricted_win.app.restricted().is_some(),
        "untrusted fixture must open restricted"
    );
    let restricted_graph = restricted_win
        .app
        .protocol_model()
        .displayed_graph()
        .clone();
    let restricted_reading = restricted_win
        .app
        .protocol_model()
        .reading()
        .cloned()
        .expect("restricted route must read through arc");

    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut trusted_win = Window::new();
    trusted_win.settle();
    trusted_win.open_protocol(dir.path());
    assert!(
        trusted_win.app.restricted().is_none(),
        "trusted fixture must not open restricted"
    );
    let trusted_graph = trusted_win.app.protocol_model().displayed_graph().clone();
    let trusted_reading = trusted_win
        .app
        .protocol_model()
        .reading()
        .cloned()
        .expect("trusted route must read through arc");

    assert_eq!(restricted_graph, trusted_graph);
    assert_eq!(restricted_reading, trusted_reading);
}

#[test]
fn agent_panels_steps_read_through_arc() {
    let (_held, _root) = isolate("agent_panels_steps_read_through_arc");
    let fixture = agent_protocol::ran_fixture("co2-per-capita");
    trust::Store::current()
        .trust(&fixture.dir)
        .expect("trust co2-per-capita fixture");
    let manifest = arc::spec::Manifest::load(&fixture.dir).expect("manifest loads");
    let expected_steps: Vec<String> = manifest
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();

    let mut win = Window::new();
    win.settle();
    win.open_protocol(&fixture.dir);

    assert!(
        win.app.panel_tiles().is_some(),
        "fixture with agent panels must open as panels"
    );
    assert!(
        win.app.protocol_model().reading().is_some(),
        "agent panels steps must come from arc's reading"
    );
    assert_eq!(
        spine_step_set(&win),
        expected_steps.into_iter().collect(),
        "agent panels spine must list every manifest step"
    );
}

#[test]
fn agent_panels_refused_manifest_opens_panels_with_warning_banner() {
    let (_held, _root) = isolate("agent_panels_refused_manifest_opens_panels_with_warning_banner");
    let fixture = agent_protocol::ran_fixture("co2-per-capita");
    trust::Store::current()
        .trust(&fixture.dir)
        .expect("trust co2-per-capita fixture");

    let manifest_path = fixture.dir.join(arc::spec::MANIFEST_FILENAME);
    let valid_manifest = std::fs::read_to_string(&manifest_path).expect("valid manifest reads");
    let mut parsed: serde_yaml::Value =
        serde_yaml::from_str(&valid_manifest).expect("manifest parses as YAML");
    let steps = parsed
        .get_mut("steps")
        .and_then(serde_yaml::Value::as_sequence_mut)
        .expect("manifest has steps");
    assert!(steps.len() >= 2, "fixture must have at least two steps");
    // Put clean_co2_per_capita ahead of raw_owid_co2 so arc refuses the step
    // order while the existing database still lets the panels open.
    steps.swap(0, 1);
    let refused_manifest = format!(
        "# reordered for refusal test\n{}",
        serde_yaml::to_string(&parsed).expect("refused manifest serialises")
    );
    assert_ne!(
        refused_manifest.len(),
        valid_manifest.len(),
        "different length guarantees FolderMark sees the restore"
    );
    std::fs::write(&manifest_path, &refused_manifest).expect("refused manifest writes");

    let expected = arc::spec::read_protocol(
        &fixture.dir,
        &arc::spec::ReadOptions {
            duckdb: run::reading_duckdb(),
        },
    )
    .expect_err("reordered manifest must be refused by arc")
    .to_string();
    // The banner gives arc's reason, then what to do about it.
    let expected = format!("{expected}\nFix arcform.yaml, then open the Protocol again.");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(&fixture.dir);

    let panels = win
        .app
        .panel_tiles()
        .and_then(|tiles| tiles.panels())
        .expect("panels must still open when arc refuses the manifest");
    assert!(
        !panels.tiles.is_empty(),
        "opened panels must contain the fixture's tiles"
    );
    assert!(
        spine_step_names(&win).is_empty(),
        "refused manifest leaves the spine empty"
    );
    assert!(
        win.error_banners().is_empty(),
        "refusal on the agent-panels route is a warning, not an error: {:?}",
        win.error_banners()
    );
    let warning = win
        .app
        .notifications()
        .iter()
        .find(|n| {
            n.severity == Severity::Warning
                && n.title == "Could not read this Protocol file"
                && n.body.as_deref() == Some(expected.as_str())
        })
        .unwrap_or_else(|| {
            panic!(
                "expected a warning banner carrying arc's refusal ({expected:?}), got: {:?}",
                win.all_banners()
            )
        });
    assert!(
        !warning.body.as_deref().unwrap_or("").contains(OFFLINE_VAR),
        "refusal must never name {OFFLINE_VAR}: {:?}",
        warning.body
    );

    // Subsequent repaints must not clear the warning banner.
    win.settle();
    assert!(
        win.app.notifications().iter().any(|n| {
            n.severity == Severity::Warning
                && n.title == "Could not read this Protocol file"
                && n.body.as_deref() == Some(expected.as_str())
        }),
        "warning banner must stay up across repaints: {:?}",
        win.all_banners()
    );

    // Direct boot (MeridianApp::assemble) also raises the warning banner.
    let booted = MeridianApp::headless(
        Boot::open(
            &manifest_path.to_string_lossy(),
            brightfield_protocol::Flow::Vertical,
            None,
        )
        .expect("Boot::open opens panels even when arc refuses the manifest"),
        Mode::Light,
    );
    assert!(
        booted
            .panel_tiles()
            .and_then(|tiles| tiles.panels())
            .is_some(),
        "direct boot must keep panels open"
    );
    assert!(
        booted.notifications().iter().any(|n| {
            n.severity == Severity::Warning
                && n.title == "Could not read this Protocol file"
                && n.body.as_deref() == Some(expected.as_str())
        }),
        "direct boot must raise the warning banner"
    );

    // Fixing the manifest and reloading panels (refresh_agent_protocol)
    // dismisses the warning banner and restores the spine.
    assert!(win.app.open_panel_with_grid(0), "panel tile opens");
    win.settle();
    std::fs::write(&manifest_path, &valid_manifest).expect("valid manifest restores");
    assert!(
        win.app.back_to_panel_tiles(),
        "returning to tiles starts a reload"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.panel_tiles_reloading() {
        assert!(
            std::time::Instant::now() < deadline,
            "panel reload never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run();
    }
    win.settle();
    assert!(
        win.app.notifications().is_empty(),
        "reloading a valid manifest must dismiss the warning banner: {:?}",
        win.all_banners()
    );
    assert!(
        !spine_step_names(&win).is_empty(),
        "restored manifest must repopulate the spine"
    );
}

#[test]
fn a_missing_model_file_reports_a_degrade() {
    let (_held, _root) = isolate("missing_model_degrade");
    let dir = hand_written::fixture("several_statements");
    std::fs::remove_file(dir.path().join("models/load_customers.sql")).expect("remove model file");

    let duckdb = run::reading_duckdb();
    let inputs =
        brightfield_shell::protocol::load_protocol_through_arc(dir.path(), duckdb.as_deref())
            .expect("missing model file opens degraded rather than failing");
    let report = inputs.degrade_report();
    assert!(
        report
            .iter()
            .any(|line| line.contains("models/load_customers.sql")),
        "expected degrade report naming missing model, got {report:?}"
    );
}

#[test]
fn a_non_arcform_yaml_manifest_is_refused_without_reading_a_sibling() {
    let (_held, _root) = isolate("non_arcform_yaml_manifest");
    let dir = hand_written::fixture("several_statements");
    let other = dir.path().join("other.yaml");
    std::fs::write(
        &other,
        "name: other_protocol\nengine: duckdb\nsteps:\n  - name: s\n    command: \"true\"\n",
    )
    .expect("write sibling manifest");

    let err = Boot::open(
        &other.to_string_lossy(),
        brightfield_protocol::Flow::Vertical,
        None,
    )
    .err()
    .expect("a non-arcform.yaml manifest must not silently open the sibling arcform.yaml");
    assert!(
        err.contains(arc::spec::MANIFEST_FILENAME),
        "refusal must state the required filename: {err}"
    );
    assert!(
        !err.contains(OFFLINE_VAR),
        "refusal must not name {OFFLINE_VAR}: {err}"
    );
}

#[test]
fn step_only_spine_row_does_not_claim_following_external_file() {
    let (_held, root) = isolate("step_only_spine_lane");
    let dir = root.join("upsert_then_load");
    std::fs::create_dir_all(dir.join("data")).expect("data dir");
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::write(dir.join("data/a.csv"), "id,v\n1,10\n").expect("a.csv");
    std::fs::write(dir.join("data/b.csv"), "id,v\n2,20\n").expect("b.csv");
    std::fs::write(
        dir.join("models/create_t.sql"),
        "CREATE OR REPLACE TABLE t (id INTEGER PRIMARY KEY, v INTEGER);\n",
    )
    .expect("create_t.sql");
    std::fs::write(
        dir.join("models/upsert_t.sql"),
        "INSERT INTO t SELECT id, v FROM read_csv_auto('data/a.csv') ON CONFLICT (id) DO UPDATE SET v = excluded.v;\n",
    )
    .expect("upsert_t.sql");
    std::fs::write(
        dir.join("models/load_u.sql"),
        "CREATE TABLE u AS SELECT * FROM read_csv_auto('data/b.csv');\n",
    )
    .expect("load_u.sql");
    std::fs::write(
        dir.join("arcform.yaml"),
        "\
name: upsert_then_load
engine: duckdb
steps:
  - name: create_t
    sql: models/create_t.sql
  - name: upsert_t
    sql: models/upsert_t.sql
  - name: load_u
    sql: models/load_u.sql
",
    )
    .expect("arcform.yaml");

    let duckdb = run::reading_duckdb();
    let inputs = brightfield_shell::protocol::load_protocol_through_arc(&dir, duckdb.as_deref())
        .expect("loads through arc");
    let model = brightfield_shell::protocol::ProtocolModel::new(
        inputs,
        brightfield_protocol::Flow::Vertical,
    );
    let rows = model.spine();
    let b_row = rows
        .iter()
        .find(|row| row.role == SpineRole::Asset && row.label == "data/b.csv")
        .expect("data/b.csv asset row in spine");
    assert!(
        b_row.lanes.from_above.is_empty(),
        "external input data/b.csv must have no incoming lane from the preceding step-only row: {rows:#?}"
    );
}

#[test]
fn boot_open_of_hand_written_protocol_sets_manifest_dir() {
    let (_held, _root) = isolate("boot_open_manifest_dir");
    let dir = hand_written::fixture("op_fetch_and_export");
    let spec = dir.path().join(arc::spec::MANIFEST_FILENAME);
    let boot = Boot::open(
        &spec.to_string_lossy(),
        brightfield_protocol::Flow::Vertical,
        None,
    )
    .expect("hand-written op Protocol opens via Boot::open");
    assert_eq!(boot.protocol.manifest_dir.as_deref(), Some(dir.path()));
}

#[test]
fn marks_show_in_the_row_and_on_the_node() {
    let (_held, _root) = isolate("marks_show_in_the_row_and_on_the_node");
    let dir = hand_written::fixture("two_creators");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust two_creators");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(
        win.error_banners().is_empty(),
        "a marked step must not refuse the Protocol: {:?}",
        win.error_banners()
    );

    let words = "orders is created by more than one step (load_orders, replace_orders), so \
                 where it came from has no single answer. Keep one step that creates it, and \
                 have the others insert into it.";
    let model = win.app.protocol_model();

    // The row: each creator's step row (standalone or merged) carries the words.
    for step in ["load_orders", "replace_orders"] {
        let row = model
            .spine()
            .into_iter()
            .find(|row| row.step_id() == Some(step))
            .unwrap_or_else(|| panic!("no spine row for {step}"));
        assert_eq!(row.marks, vec![words.to_string()], "{step}");
    }
    // ...and the drawn row puts a flag after its name. `replace_orders` owns
    // the merged `orders` outcome row and precedes the superseded standalone
    // `load_orders` step row in the stage band.
    let flagged: Vec<&str> = win
        .app
        .spine_rows()
        .iter()
        .filter(|row| row.flag.is_some())
        .filter_map(|row| row.step.as_deref())
        .collect();
    assert_eq!(flagged, vec!["replace_orders", "load_orders"]);

    // The node: `orders` carries the issue badge, and the inspector's Issue
    // field says why.
    let graph = model.displayed_graph();
    let orders: Vec<_> = graph
        .nodes
        .values()
        .filter(|n| n.label == "orders")
        .collect();
    assert!(!orders.is_empty(), "no orders node: {:?}", graph.nodes);
    for node in orders {
        assert_eq!(node.issue.as_deref(), Some(words), "{}", node.id);
        // What the inspector shows with `orders` selected.
        let facts = brightfield_protocol::panel::inspector_for(
            graph,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            Some(&node.id),
        );
        assert_eq!(facts.issue.as_deref(), Some(words), "{}", node.id);
    }
}

#[test]
fn an_unmarked_hand_written_protocol_draws_no_flag() {
    let (_held, _root) = isolate("an_unmarked_hand_written_protocol_draws_no_flag");
    let dir = hand_written::fixture("create_then_upsert");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(win.app.spine_rows().iter().all(|row| row.flag.is_none()));
    assert!(win
        .app
        .protocol_model()
        .spine()
        .iter()
        .all(|row| row.marks.is_empty()));
}

/// The folder arc keeps a Protocol's working database in for this process,
/// which a run the test starts has to share with the window that reads it.
fn arc_db_dir() -> PathBuf {
    scratch();
    PathBuf::from(std::env::var_os("ARCFORM_DB_DIR").expect("arc's stores are set"))
}

/// `create_then_upsert` in a folder of its own, run once by the pinned arc.
fn ran_create_then_upsert() -> tempfile::TempDir {
    let dir = hand_written::fixture("create_then_upsert");
    let out = run_pinned_arc(dir.path(), &arc_db_dir(), &["run"]);
    assert!(
        out.status.success(),
        "pinned arc run failed on create_then_upsert:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    dir
}

const FILTER: &str = "amount > 20";
const FILTER_STEP: &str = "orders_filtered_by_amount";

#[test]
fn a_trusted_hand_written_protocol_takes_a_new_step_through_arc() {
    use brightfield_shell::generated::KnownOperation;

    let (_held, _root) = isolate("takes_a_new_step_through_arc");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let manifest_path = dir.path().join(arc::spec::MANIFEST_FILENAME);
    let before = std::fs::read(&manifest_path).expect("the manifest reads");

    // What `arc operation record` writes for the same step, asked directly
    // in a second copy of the folder.
    let direct = hand_written::fixture("create_then_upsert");
    brightfield_shell::operation::record(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        direct.path(),
        KnownOperation::FilterRows.long_name(),
        "orders",
        FILTER_STEP,
        &[(KnownOperation::FilterRows.argument_key(), FILTER)],
    )
    .expect("arc records the step directly");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());

    // The grid of a table the run made holds its rows.
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(
        snapshot_folder(dir.path()).get(Path::new("arcform.yaml")),
        Some(&before),
        "showing a table's grid must leave the manifest as it was"
    );

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some(FILTER.to_string()),
            order: None,
        });
    win.settle();
    let ctx = win.ctx.clone();
    let saved = win
        .app
        .save_protocol(&ctx)
        .expect("a trusted hand-written Protocol has a Protocol to save");
    win.settle();
    assert_eq!(saved.as_deref(), Ok(manifest_path.as_path()));
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());

    // Every byte before the new step is as it was, and the step is arc's.
    let after = std::fs::read(&manifest_path).expect("the manifest reads");
    assert!(
        after.len() > before.len() && after.starts_with(&before),
        "the manifest must keep every byte it held and end with the new step:\n{}",
        String::from_utf8_lossy(&after)
    );
    assert_eq!(
        String::from_utf8_lossy(&after),
        std::fs::read_to_string(direct.path().join(arc::spec::MANIFEST_FILENAME))
            .expect("the direct manifest reads"),
        "the manifest must be the one `arc operation record` writes"
    );
    let manifest = arc::spec::Manifest::load(dir.path()).expect("the manifest still loads");
    let step = manifest.top_level_steps().last().expect("a last step");
    assert_eq!(step.name, FILTER_STEP);
    let model = step.sql.as_ref().expect("a sql step");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(model)).expect("the model reads"),
        std::fs::read_to_string(direct.path().join(model)).expect("the direct model reads"),
        "the step's model must be the one `arc operation record` writes"
    );

    // The window shows the Protocol the folder now holds, still through arc.
    assert!(win.app.protocol_model().reading().is_some());
    assert_eq!(
        spine_step_set(&win),
        ["create_orders", "upsert_orders", FILTER_STEP]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    assert!(!win.app.chart_doc().grid_view_unrecorded());

    // And a second window opens it as any hand-written Protocol.
    let mut again = Window::new();
    again.settle();
    again.open_protocol(dir.path());
    assert!(
        again.error_banners().is_empty(),
        "{:?}",
        again.error_banners()
    );
    assert_eq!(
        spine_step_set(&again),
        ["create_orders", "upsert_orders", FILTER_STEP]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
}

/// **A click on a hand-written step's row in the spine opens its table's grid,
/// and the Editor shows the file the step's `sql:` names.** Opened from its
/// folder, run and trusted, the Protocol carries a generated record that lists
/// only steps arc recorded from a grid, so the author's own step is read from
/// its file.
#[test]
fn a_click_on_a_hand_written_sql_step_row_shows_its_sql_in_the_editor() {
    let (_held, _root) = isolate("hand_written_step_row_sql");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    let row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("create_orders"))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no step row for create_orders: {:?}",
                spine_step_names(&win)
            )
        });
    assert!(row.control, "the step row does not answer a click");
    // Under the zero-dead-click spine, every step row (including write-nothing
    // or in-place upsert steps) answers a click by picking that step.
    let upsert = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.matches_step("upsert_orders"))
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "no step row for upsert_orders: {:?}",
                spine_step_names(&win)
            )
        });
    assert!(
        upsert.control,
        "every step row answers a click under Pick::Step"
    );
    let create_target = row
        .step_rect
        .expect("create_orders row must expose a clickable step target");
    win.click(create_target.center());
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("create_orders"),
        "the click on create_orders did not pick the step exclusively"
    );
    assert!(win.app.protocol_model().selected().is_none());
    // Clicking the table's asset row opens its grid and shows its producing
    // step's SQL in the Editor.
    win.show_grid_of("orders");
    win.settle();
    assert_eq!(
        win.held_table().as_deref(),
        Some("orders"),
        "the click on orders did not hold the table"
    );
    let want = std::fs::read_to_string(dir.path().join("models/create_orders.sql"))
        .expect("the step's file reads");
    assert_eq!(
        win.app.chart_doc().step_sql(),
        Some(&("create_orders".to_string(), want)),
        "the Editor is not given the hand-written step's SQL"
    );
}

/// **A click on a step's row does not select the next step's input.** In
/// `two_creators`, the graph gives `load_orders` no node, since the later
/// `replace_orders` is the table's creator, and the row under it is the file
/// `replace_orders` reads. Clicking `load_orders` picks the step exclusively
/// (`Pick::Step`) and leaves the asset selection empty rather than moving it
/// onto that file.
#[test]
fn a_step_rows_click_never_selects_the_next_steps_input() {
    let (_held, _root) = isolate("step_row_next_input");
    let dir = hand_written::fixture("two_creators");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    let rows = win.app.spine_rows().to_vec();
    let row = rows
        .iter()
        .find(|r| r.role == SpineRole::Step && r.label == "load_orders")
        .cloned()
        .unwrap_or_else(|| panic!("no step row for load_orders: {:?}", spine_step_names(&win)));
    assert!(
        row.control,
        "every step row answers a click under Pick::Step"
    );
    win.click(row.rect.center());
    win.settle();
    assert_eq!(
        win.app.protocol_model().picked_step().map(String::as_str),
        Some("load_orders"),
        "clicking load_orders did not pick the step exclusively"
    );
    assert_eq!(
        win.app.protocol_model().selected(),
        None,
        "a click on load_orders must not select the next step's input asset"
    );
}

#[test]
fn an_untrusted_hand_written_protocol_records_nothing() {
    let (_held, _root) = isolate("an_untrusted_records_nothing");
    let dir = ran_create_then_upsert();
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(win.app.restricted().is_some(), "must open restricted");

    win.show_grid_of("orders");
    assert_eq!(
        win.held_table(),
        None,
        "a restricted Protocol holds no table to add a step to"
    );
    let trust_it = "needs a trusted Protocol. Trust this Protocol in the banner over the canvas.";
    for verb in [
        "filter-rows-at-cursor",
        "sort-rows-at-cursor",
        "hide-column",
    ] {
        match win.app.availability_of(verb) {
            Some(brightfield_keys::Availability::Missing(why)) => {
                assert!(why.ends_with(trust_it), "{verb}: {why}");
            }
            other => panic!("{verb} must be greyed while restricted: {other:?}"),
        }
    }
    assert_eq!(
        win.app
            .availability_of("run-protocol")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some("Run needs a trusted Protocol. Trust this Protocol in the banner over the canvas."),
        "a greyed Run asks for trust, not for a Protocol to be opened"
    );
    assert_eq!(
        win.app.unheld_grid_said(),
        Some(brightfield_shell::window::UNHELD_UNTRUSTED),
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app.save_protocol(&ctx).is_none(),
        "a restricted Protocol has nothing to save"
    );
    win.settle();
    assert_eq!(snapshot_folder(dir.path()), before);
}

#[test]
fn a_never_run_hand_written_protocol_offers_no_table_to_start_from() {
    let (_held, _root) = isolate("a_never_run_offers_no_table");
    let dir = hand_written::fixture("create_then_upsert");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");

    assert_eq!(win.held_table(), None);
    assert_eq!(
        win.app.unheld_grid_said(),
        Some(brightfield_shell::window::UNHELD_NOT_RUN),
    );
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert!(
        win.app.notifications().is_empty(),
        "a Protocol that has not run is no failure"
    );
    assert_eq!(snapshot_folder(dir.path()), before);
}

#[test]
fn a_kept_step_is_laid_out_after_the_authors_steps_and_saved_through_arc() {
    use brightfield_shell::operation::StepRequest;
    use brightfield_shell::operation_ui::draft::draft_model;

    let (_held, _root) = isolate("a_kept_step_is_laid_out_and_saved");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let manifest_path = dir.path().join(arc::spec::MANIFEST_FILENAME);
    let before = std::fs::read(&manifest_path).expect("the manifest reads");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));

    // Keep a hide-column draft on the held table: no file is written, and
    // the step is laid out after the author's own, not recorded.
    let name = "orders_without_customer";
    let request = StepRequest {
        long_name: "hide-column".to_string(),
        on: Some("orders".to_string()),
        reads: Vec::new(),
        args: vec![("column".to_string(), "customer".to_string())],
    };
    let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));
    let model = draft_model(&runner, name, &request)
        .expect("arc drafts the step")
        .model;
    let ctx = win.ctx.clone();
    assert!(
        win.app
            .keep_draft(&ctx, name.to_string(), request, model.clone()),
        "banners: {:?}",
        win.error_banners()
    );
    win.settle();
    assert_eq!(
        std::fs::read(&manifest_path).expect("the manifest reads"),
        before,
        "keeping a step writes nothing"
    );
    assert_eq!(
        spine_step_set(&win),
        ["create_orders", "upsert_orders", name]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    assert!(
        win.app.protocol_model().is_typed(name),
        "the kept step is not recorded yet"
    );
    let graph = win.app.protocol_model().displayed_graph();
    assert!(
        graph.nodes.values().any(|n| n.label == name),
        "the kept step's table is drawn: {:?}",
        graph.nodes.keys().collect::<Vec<_>>()
    );

    // Save records it through arc, after every byte the manifest held.
    let saved = win
        .app
        .save_protocol(&ctx)
        .expect("a Protocol to save")
        .expect("the Save records the step");
    win.settle();
    assert_eq!(saved, manifest_path);
    let after = std::fs::read(&manifest_path).expect("the manifest reads");
    assert!(after.len() > before.len() && after.starts_with(&before));
    let manifest = arc::spec::Manifest::load(dir.path()).expect("the manifest still loads");
    let step = manifest.top_level_steps().last().expect("a last step");
    assert_eq!(step.name, name);
    assert_eq!(
        std::fs::read_to_string(dir.path().join(step.sql.as_ref().expect("a sql step")))
            .expect("the model reads"),
        model,
        "the recorded model is the one arc drafted"
    );
    assert!(
        !win.app.protocol_model().is_typed(name),
        "the step is recorded now"
    );
    assert_eq!(
        spine_step_set(&win),
        ["create_orders", "upsert_orders", name]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
}

/// Draw frames until no run is under way, and the frames after it lands.
fn wait_for_the_run(win: &mut Window) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    while win.app.run_in_progress() {
        assert!(
            std::time::Instant::now() < deadline,
            "the run never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run();
    }
    win.settle();
}

/// The rows of the table the grid drew.
fn grid_rows(win: &Window) -> Option<u64> {
    win.app.chart_doc().grid_drawn().map(|drawn| drawn.rows)
}

/// **A held table of a hand-written Protocol offers no column format**: its rows are a temporary
/// copy, whose record would be deleted with it, so a format chosen there could not be kept.
#[test]
fn a_held_table_offers_no_column_format() {
    let (_held, _root) = isolate("a_held_table_offers_no_column_format");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    win.app.chart_doc_mut().select_column("amount");
    // The format drop-down is the Inspector tab's; a grid opens the rail on
    // Columns, where no drop-down draws whatever the table.
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .selected_column()
            .is_some_and(|c| c.column == "amount"),
        "amount is selected"
    );
    assert!(
        win.app
            .inspector_sections()
            .iter()
            .any(|(section, _)| *section == brightfield_shell::inspector::Section::Column),
        "the Inspector drew the column's section: {:?}",
        win.app.inspector_sections()
    );
    assert_eq!(win.app.inspector_format().get(), None);
}

#[test]
fn a_run_from_the_window_reads_the_held_table_again() {
    let (_held, _root) = isolate("a_run_reads_the_held_table_again");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));
    let on_the_grid = win.app.canvas_holds().clone();

    // The data the Protocol loads gains a row, and the window runs it.
    let csv = dir.path().join("data/orders.csv");
    let mut text = std::fs::read_to_string(&csv).expect("the data reads");
    text.push_str("105,Eli,12.75\n");
    std::fs::write(&csv, text).expect("the data writes");
    let ctx = win.ctx.clone();
    assert!(
        win.app.run_protocol(&ctx),
        "Run acts on a hand-written Protocol whose table the window holds: {:?}",
        win.error_banners()
    );
    wait_for_the_run(&mut win);

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(win.app.canvas_holds(), &on_the_grid);
    assert_eq!(grid_rows(&win), Some(5), "the grid lists what the run made");
    assert!(win.app.protocol_model().reading().is_some());

    // With a step kept and not yet saved, a run leaves the held rows alone:
    // the run records the step, and the document holding it is not replaced.
    let name = "orders_without_customer";
    let request = brightfield_shell::operation::StepRequest {
        long_name: "hide-column".to_string(),
        on: Some("orders".to_string()),
        reads: Vec::new(),
        args: vec![("column".to_string(), "customer".to_string())],
    };
    let runner = Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"));
    let model = brightfield_shell::operation_ui::draft::draft_model(&runner, name, &request)
        .expect("arc drafts the step")
        .model;
    assert!(win.app.keep_draft(&ctx, name.to_string(), request, model));
    win.settle();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(
        spine_step_set(&win),
        ["create_orders", "upsert_orders", name]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    assert!(!win.app.protocol_model().is_typed(name));
}

#[test]
fn a_trusted_never_run_hand_written_protocol_runs_from_the_window() {
    let (_held, _root) = isolate("a_trusted_never_run_runs_from_the_window");
    let dir = hand_written::fixture("create_then_upsert");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(win.held_table(), None);
    assert_eq!(win.app.held_protocol_dir().as_deref(), Some(dir.path()));
    assert_eq!(
        win.app.availability_of("run-protocol"),
        Some(brightfield_keys::Availability::Available),
        "Run must be available on a trusted hand-written Protocol before a table is held"
    );
    let before_states = spine_step_states(&win);
    assert_eq!(
        before_states,
        BTreeMap::from([
            ("create_orders".to_string(), Some(SpineState::NotRun)),
            ("upsert_orders".to_string(), Some(SpineState::NotRun)),
        ])
    );

    let ctx = win.ctx.clone();
    assert!(
        win.app.run_protocol(&ctx),
        "Run must start on a trusted never-run hand-written Protocol: {:?}",
        win.error_banners()
    );
    wait_for_the_run(&mut win);

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert!(win.app.protocol_model().reading().is_some());
    let after_states = spine_step_states(&win);
    assert_eq!(
        after_states,
        BTreeMap::from([
            ("create_orders".to_string(), Some(SpineState::Ok)),
            ("upsert_orders".to_string(), Some(SpineState::Ok)),
        ]),
        "the landed run must reload through arc's reading and show each step's state"
    );

    // The grid of a table the run made now opens and holds its rows.
    win.show_grid_of("orders");
    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));
}

#[test]
fn running_from_an_unheld_grid_opens_the_table_when_the_run_lands() {
    let (_held, _root) = isolate("running_from_an_unheld_grid_opens_the_table");
    let dir = hand_written::fixture("create_then_upsert");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table(), None);
    assert_eq!(
        win.app.unheld_grid_said(),
        Some(brightfield_shell::window::UNHELD_NOT_RUN),
    );

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));
}

#[test]
fn untrust_and_folder_gone_see_a_trusted_hand_written_protocol_with_no_table_held() {
    let (_held, _root) = isolate("untrust_and_folder_gone_without_held_table");

    // Untrust sees the folder, revokes trust and reopens restricted.
    let dir = hand_written::fixture("create_then_upsert");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    assert_eq!(win.held_table(), None);
    assert_eq!(win.app.held_protocol_dir().as_deref(), Some(dir.path()));
    assert_eq!(
        win.app.availability_of("untrust-protocol"),
        Some(brightfield_keys::Availability::Available)
    );
    let ctx = win.ctx.clone();
    assert!(win.app.untrust_open_protocol(&ctx));
    win.settle();
    assert!(
        win.app.restricted().is_some(),
        "Untrust must reopen the hand-written Protocol restricted"
    );
    assert_eq!(
        win.app
            .availability_of("run-protocol")
            .as_ref()
            .and_then(brightfield_keys::Availability::missing),
        Some("Run needs a trusted Protocol. Trust this Protocol in the banner over the canvas.")
    );

    // Folder-gone check sees the folder and refuses Run without recreating it.
    let gone = hand_written::fixture("create_then_upsert");
    let gone_path = gone.path().to_path_buf();
    trust::Store::current()
        .trust(&gone_path)
        .expect("trust create_then_upsert");
    let mut gone_win = Window::new();
    gone_win.settle();
    gone_win.open_protocol(&gone_path);
    assert_eq!(gone_win.held_table(), None);
    assert_eq!(
        gone_win.app.held_protocol_dir().as_deref(),
        Some(gone_path.as_path())
    );
    std::fs::remove_dir_all(&gone_path).expect("remove the open Protocol folder");
    gone_win.settle();
    assert!(
        gone_win
            .app
            .notifications()
            .iter()
            .any(|n| n.title == brightfield_shell::window::FOLDER_GONE_TITLE),
        "expected folder-gone banner, got: {:?}",
        gone_win
            .app
            .notifications()
            .iter()
            .map(|n| &n.title)
            .collect::<Vec<_>>()
    );
    let gone_ctx = gone_win.ctx.clone();
    assert!(
        !gone_win.app.run_protocol(&gone_ctx),
        "Run must refuse when the open hand-written Protocol folder is gone"
    );
    assert!(
        !gone_path.exists(),
        "refusing Run must not recreate the removed folder"
    );
}

#[test]
fn a_run_that_no_longer_makes_the_held_table_raises_a_banner() {
    let (_held, _root) = isolate("run_no_longer_makes_held_table");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let original_manifest =
        std::fs::read_to_string(dir.path().join("arcform.yaml")).expect("manifest reads");
    let original_create = std::fs::read_to_string(dir.path().join("models/create_orders.sql"))
        .expect("create_orders.sql reads");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));

    // Change the Protocol so it creates `other_orders` instead of `orders`,
    // without touching the old `orders` table in DuckDB.
    std::fs::write(
        dir.path().join("models/create_other.sql"),
        "CREATE OR REPLACE TABLE other_orders AS SELECT 1 AS id;\n",
    )
    .expect("create_other.sql writes");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        "name: create_then_upsert\nengine: duckdb\nsteps:\n  - name: create_other\n    sql: models/create_other.sql\n",
    )
    .expect("arcform.yaml writes");

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    let warning = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "The last run did not make orders")
        .unwrap_or_else(|| {
            panic!(
                "expected a warning banner naming orders, got: {:?}",
                win.all_banners()
            )
        });
    assert_eq!(warning.severity, Severity::Warning);
    assert!(
        warning
            .body
            .as_deref()
            .is_some_and(|b| b.contains("previous run")),
        "banner body should note the grid shows earlier rows: {:?}",
        warning.body
    );
    assert_eq!(grid_rows(&win), Some(4), "the grid keeps the earlier rows");

    // A subsequent repaint must not clear the banner.
    win.settle();
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "The last run did not make orders"),
        "the banner stayed up across repaints"
    );

    // Keep `orders` in the Protocol's graph, but have the run drop it so the
    // database no longer holds it (`take_run_table` returns `Ok(false)`).
    std::fs::write(
        dir.path().join("models/create_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id;\nDROP TABLE orders;\n",
    )
    .expect("create_orders.sql writes");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        "name: create_then_upsert\nengine: duckdb\nsteps:\n  - name: create_orders\n    sql: models/create_orders.sql\n",
    )
    .expect("arcform.yaml writes");
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    let dropped_warning = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "The last run did not make orders")
        .unwrap_or_else(|| {
            panic!(
                "expected a warning banner after dropping orders, got: {:?}",
                win.all_banners()
            )
        });
    assert_eq!(dropped_warning.severity, Severity::Warning);
    assert_eq!(grid_rows(&win), Some(4));

    // Restoring the Protocol so it makes `orders` again clears the banner and
    // refreshes the grid.
    std::fs::write(dir.path().join("models/create_orders.sql"), original_create)
        .expect("create_orders.sql restores");
    std::fs::write(dir.path().join("arcform.yaml"), original_manifest)
        .expect("arcform.yaml restores");
    let csv = dir.path().join("data/orders.csv");
    let mut text = std::fs::read_to_string(&csv).expect("orders.csv reads");
    text.push_str("105,Eli,12.75\n");
    std::fs::write(&csv, text).expect("orders.csv writes");

    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);
    assert!(
        win.app.notifications().is_empty(),
        "a successful re-read must dismiss the banner: {:?}",
        win.all_banners()
    );
    assert_eq!(grid_rows(&win), Some(5));
}

#[test]
fn a_run_whose_held_table_cannot_be_read_again_raises_an_error_banner() {
    let (_held, _root) = isolate("run_held_table_read_error");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));

    // Turn `orders` into a view whose base table is dropped, so the run
    // succeeds while copying `orders` back out of DuckDB fails with an error.
    std::fs::write(
        dir.path().join("models/create_orders.sql"),
        "CREATE OR REPLACE TABLE scratch AS SELECT 1 AS id;\n\
         DROP TABLE IF EXISTS orders;\n\
         CREATE OR REPLACE VIEW orders AS SELECT * FROM scratch;\n\
         DROP TABLE scratch;\n",
    )
    .expect("create_orders.sql writes");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        "name: create_then_upsert\nengine: duckdb\nsteps:\n  - name: create_orders\n    sql: models/create_orders.sql\n",
    )
    .expect("arcform.yaml writes");

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    let err = win
        .app
        .notifications()
        .iter()
        .find(|n| n.title == "Could not read the rows of orders")
        .unwrap_or_else(|| {
            panic!(
                "expected an error banner for orders, got: {:?}",
                win.all_banners()
            )
        });
    assert_eq!(err.severity, Severity::Error);
    let body = err.body.as_deref().unwrap_or("");
    assert!(
        body.contains("previous run") && body.contains("copying it"),
        "expected previous-run note and DuckDB copy error in banner body, got: {body:?}"
    );
    assert_eq!(grid_rows(&win), Some(4), "the grid keeps the earlier rows");
}

#[test]
fn a_run_leaves_the_held_document_alone_while_it_has_unsaved_work() {
    let (_held, _root) = isolate("run_leaves_unsaved_held_document_alone");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    assert_eq!(win.held_table().as_deref(), Some("orders"));
    assert_eq!(grid_rows(&win), Some(4));

    // Mark unsaved chart work on the held document, then change the Protocol
    // so it no longer makes `orders` and run it.
    win.app.chart_doc_mut().mark_draft_edited();
    assert!(win.app.chart_doc().has_unsaved_work());
    std::fs::write(
        dir.path().join("models/create_other.sql"),
        "CREATE OR REPLACE TABLE other_orders AS SELECT 1 AS id;\n",
    )
    .expect("create_other.sql writes");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        "name: create_then_upsert\nengine: duckdb\nsteps:\n  - name: create_other\n    sql: models/create_other.sql\n",
    )
    .expect("arcform.yaml writes");

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    let banners = win.all_banners();
    assert!(
        banners.len() == 1 && banners[0].contains("orders shows rows from before the last run"),
        "unsaved work skips the re-read, and one banner says so: {banners:?}"
    );
    assert!(win.app.chart_doc().has_unsaved_work());
    assert_eq!(grid_rows(&win), Some(4));
}

/// A run that fails says nothing of new rows over a table with unsaved work.
#[test]
fn a_failed_run_says_nothing_of_new_rows_over_unsaved_work() {
    let (_held, _root) = isolate("failed_run_over_unsaved_work");
    let dir = ran_create_then_upsert();
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    win.show_grid_of("orders");
    win.app.chart_doc_mut().mark_draft_edited();
    std::fs::write(
        dir.path().join("models/create_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM no_such_table;\n",
    )
    .expect("create_orders.sql writes");

    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    wait_for_the_run(&mut win);

    let banners = win.all_banners();
    let word = win.app.protocol_model().last_run_word();
    assert_eq!(word, "failed", "the run did not fail");
    assert!(
        !banners
            .iter()
            .any(|b| b.contains("from before the last run")),
        "{banners:?}"
    );
    assert!(win.app.chart_doc().has_unsaved_work());
    assert_eq!(grid_rows(&win), Some(4));
}

/// A table kept over its earlier rows as a run landed shows the run's once its grid is opened
/// again from a chart drawn over another table too.
#[test]
fn a_kept_table_opened_again_from_a_chart_shows_the_runs_rows() {
    use brightfield_shell::grid_foot::FootField;
    let (_held, _root) = isolate("kept_table_opened_again_from_a_chart");
    let dir = ran_create_then_upsert();
    std::fs::create_dir_all(dir.path().join("charts")).expect("a folder");
    std::fs::write(
        dir.path().join("charts/amounts.yaml"),
        "plot:\n  - mark: dot\n    data: { from: orders }\n    x: order_id\n    y: amount\n  - mark: dot\n    data: { from: doubled }\n    x: order_id\n    y: amount\n",
    )
    .expect("the chart");
    let manifest = dir.path().join("arcform.yaml");
    let steps = std::fs::read_to_string(&manifest).expect("the manifest reads");
    let doubled = "  - name: doubled\n    sql: models/doubled.sql\n";
    std::fs::write(&manifest, format!("{}\n{doubled}", steps.trim_end())).expect("the manifest");
    std::fs::write(
        dir.path().join("models/doubled.sql"),
        "CREATE OR REPLACE TABLE doubled AS SELECT order_id, amount * 2 AS amount FROM orders;\n",
    )
    .expect("the step");
    trust::Store::current()
        .trust(dir.path())
        .expect("trust create_then_upsert");
    // Enough rows for the table to have a dashboard of its own.
    let csv = dir.path().join("data/orders.csv");
    let add_rows = |ids: std::ops::Range<usize>| {
        let mut text = std::fs::read_to_string(&csv).expect("the data reads");
        for id in ids {
            text.push_str(&format!("{id},Eli,{}.75\n", id * id % 17));
        }
        std::fs::write(&csv, text).expect("the data writes");
    };
    add_rows(200..220);
    let out = brightfield_shell::run::arc_with_args(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        dir.path(),
        &["run"],
    );
    assert!(out.succeeded, "{}\n{}", out.stdout, out.stderr);
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    // The last step's table is the one the Protocol opens on.
    assert_eq!(win.held_table().as_deref(), Some("doubled"));
    win.show_grid_of("doubled");
    let held_rows = |win: &Window| win.app.protocol_model().columns()[0].rows;
    let before = held_rows(&win);

    add_rows(220..221);
    let ctx = win.ctx.clone();
    assert!(win.app.run_protocol(&ctx), "{:?}", win.error_banners());
    win.app
        .chart_doc_mut()
        .foot_offer(FootField::Where, "order_id < 5".to_owned());
    wait_for_the_run(&mut win);
    let old = |win: &Window| {
        let banners = win.all_banners();
        banners
            .iter()
            .any(|b| b.contains("from before the last run"))
    };
    assert!(old(&win), "{:?}", win.all_banners());
    assert_eq!(held_rows(&win), before);

    for label in ["amounts", "doubled"] {
        let rows = win.app.spine_rows().to_vec();
        let labels: Vec<_> = rows.iter().map(|r| &r.label).collect();
        let row = rows.iter().find(|r| r.label == label);
        let row = row.unwrap_or_else(|| panic!("no row {label}: {labels:?}"));
        win.click(row.rect.center());
        win.settle();
    }
    assert_eq!(held_rows(&win), before + 1, "{:?}", win.all_banners());
    assert!(!old(&win), "{:?}", win.all_banners());
}

/// In the managed edition a Protocol with a `command:` step opens restricted
/// however it is trusted, and its band offers no trust: the grid and the
/// operations send the analyst to the full edition, not to a Trust that is
/// not there.
#[cfg(feature = "managed-edition")]
#[test]
fn a_protocol_beyond_the_edition_does_not_ask_for_trust() {
    let (_held, root) = isolate("beyond_the_edition_does_not_ask_for_trust");
    // A copy under this test's own root, which is granted below.
    let fixture = hand_written::fixture("command_declared");
    let dir = root.join("protocols/command_declared");
    for (file, bytes) in snapshot_folder(fixture.path()) {
        let to = dir.join(file);
        std::fs::create_dir_all(to.parent().expect("a parent")).expect("a folder");
        std::fs::write(to, bytes).expect("the file writes");
    }
    trust::Store::current()
        .trust(&dir)
        .expect("trust command_declared");
    // The managed edition opens a folder it has been granted without asking.
    brightfield_shell::grants::store()
        .grant(&dir)
        .expect("the Protocol's folder is granted");

    let mut win = Window::new();
    win.settle();
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &dir.to_string_lossy());
    win.settle();
    let banners: Vec<String> = win
        .app
        .notifications()
        .iter()
        .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
        .collect();
    let restricted = win
        .app
        .restricted()
        .unwrap_or_else(|| panic!("opens restricted; banners: {banners:?}"));
    assert!(restricted.beyond.is_some(), "restricted by the edition");

    let table = win
        .app
        .protocol_model()
        .tables()
        .into_iter()
        .map(|(_, label, _)| label)
        .next()
        .expect("a tabular node in the Protocol");
    win.show_grid_of(&table);
    assert_eq!(
        win.app.unheld_grid_said(),
        Some(brightfield_shell::window::UNHELD_BEYOND_EDITION),
    );
    match win.app.availability_of("filter-rows-at-cursor") {
        Some(brightfield_keys::Availability::Missing(why)) => {
            assert!(why.ends_with("needs Brightfield Studio."), "{why}");
            assert!(!why.contains("trust"), "{why}");
        }
        other => panic!("filter must be greyed: {other:?}"),
    }
}

#[test]
fn opendal_fetch_and_uv_open_through_arc_with_their_edges_and_no_chip() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        dir.path().join("arcform.yaml"),
        r#"name: opendal_and_uv
engine: duckdb
steps:
  - name: fetch_breweries
    op: opendal_fetch@1
    with:
      from: s3://example-bucket/raw/breweries.csv
      to: raw/breweries.csv
  - name: summarise
    op: uv@1
    with:
      script: scripts/summarise.py
      sha256: 9f2c4e8b1a7d3f6e0c5b8a2d4f1e7c9b3a6d0f8e2c5b7a1d4f9e3c6b0a8d2f5e
      reads: [raw/breweries.csv]
      produces: [build/summary.parquet]
"#,
    )
    .expect("write manifest");

    let inputs =
        brightfield_shell::protocol::load_protocol_through_arc(dir.path(), None).expect("opens");
    let g = &inputs.graph_full;
    assert!(
        g.nodes
            .values()
            .all(|n| n.kind != brightfield_protocol::AssetKind::Opaque),
        "neither opendal_fetch nor uv may draw an opaque chip: {:?}",
        g.nodes
    );
    assert!(
        g.nodes.values().all(|n| n.issue.is_none()),
        "neither step should carry an unknown-operator mark: {:?}",
        g.nodes
    );
    assert_eq!(
        g.nodes["source.opendal_and_uv.s3://example-bucket/raw/breweries.csv"].label,
        "example-bucket"
    );
    assert!(g.edges.iter().any(|e| {
        e.from == "source.opendal_and_uv.s3://example-bucket/raw/breweries.csv"
            && e.to == "file.opendal_and_uv.raw/breweries.csv"
            && e.via.as_deref() == Some("fetch_breweries")
    }));
    assert!(g.edges.iter().any(|e| {
        e.from == "file.opendal_and_uv.raw/breweries.csv"
            && e.to == "file.opendal_and_uv.build/summary.parquet"
            && e.via.as_deref() == Some("summarise")
    }));

    // arc knows both operators, so the full edition refuses neither step, and the managed
    // edition refuses the uv step alone.
    let manifest = brightfield_shell::unknown_operator::load_manifest(dir.path()).expect("loads");
    let beyond = |edition| {
        brightfield_shell::beyond_edition::every_step_beyond(dir.path(), &manifest, edition)
            .into_iter()
            .map(|b| b.step)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        beyond(brightfield_shell::edition::Edition::Full),
        [""; 0],
        "the full edition refuses neither"
    );
    assert_eq!(
        beyond(brightfield_shell::edition::Edition::Managed),
        ["summarise"]
    );
}

/// arc lists `opendal_fetch` whether or not its `opendal` feature is on, and needs the feature to
/// run it, so a run is what shows the window's child process has it.
#[test]
fn a_run_fetches_an_opendal_step_into_the_protocols_folder() {
    agent_protocol::arc_stores();
    let dir = tempfile::tempdir().expect("tempdir");
    let served = b"id,name\n1,Two Birds\n".to_vec();
    let stub = http_stub::Stub::declaring_length(served.clone());
    std::fs::write(
        dir.path().join("arcform.yaml"),
        format!(
            r#"name: opendal_run
engine: duckdb
steps:
  - name: fetch_breweries
    op: opendal_fetch@1
    with:
      from: "{}"
      to: raw/breweries.csv
"#,
            stub.url_of("breweries.csv")
        ),
    )
    .expect("write manifest");

    let finished = run::Run::begin(&runner(), dir.path(), || {}).wait();
    assert!(finished.succeeded, "the run succeeds:\n{}", finished.log);
    let fetched = std::fs::read(dir.path().join("raw/breweries.csv")).expect("the file is there");
    assert_eq!(fetched, served);
}

/// Write a Protocol into `dir` that loads `codes` from a CSV, measures it, and
/// checks it twice: a `warn` check for a blank label, then an `error` check
/// for a duplicated code. The error check is last, so its failure leaves no
/// step unreached.
fn write_checked_protocol(dir: &Path, csv: &str) {
    std::fs::create_dir_all(dir.join("models")).expect("models folder");
    std::fs::create_dir_all(dir.join("checks")).expect("checks folder");
    std::fs::create_dir_all(dir.join("data")).expect("data folder");
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        "name: checked_codes\n\
         steps:\n\
         \x20 - name: load\n\
         \x20   sql: models/load.sql\n\
         \x20   description: Load the codes\n\
         \x20 - name: size\n\
         \x20   measure: checks/size.sql\n\
         \x20   description: Count the codes\n\
         \x20 - name: blank_label\n\
         \x20   check: checks/blank_label.sql\n\
         \x20   risk: a code with no label publishes a key nobody can read\n\
         \x20   severity: warn\n\
         \x20   description: Find codes with no label\n\
         \x20 - name: unique\n\
         \x20   check: checks/unique.sql\n\
         \x20   risk: a duplicated code publishes two meanings for one key\n\
         \x20   description: Find duplicated codes\n",
    )
    .expect("manifest");
    std::fs::write(
        dir.join("models/load.sql"),
        "CREATE OR REPLACE TABLE codes AS SELECT * FROM read_csv('data/codes.csv', header = true, all_varchar = true);\n",
    )
    .expect("load model");
    std::fs::write(
        dir.join("checks/size.sql"),
        "SELECT count(*) AS codes FROM codes;\n",
    )
    .expect("measure");
    std::fs::write(
        dir.join("checks/blank_label.sql"),
        "SELECT code FROM codes WHERE label IS NULL OR trim(label) = '';\n",
    )
    .expect("warn check");
    std::fs::write(
        dir.join("checks/unique.sql"),
        "SELECT code, count(*) AS copies FROM codes GROUP BY code HAVING count(*) > 1;\n",
    )
    .expect("error check");
    std::fs::write(dir.join("data/codes.csv"), csv).expect("codes");
}

/// **A run's checks and measures show in the window.** A first run passes
/// both checks; a second, over data with a blank label and a duplicated code,
/// warns on one and fails the other. Opened, the window lists both in
/// Problems with their risk lines and failing rows, says on each check's spine
/// row how it fared, and gives the table's measures with their change from
/// the first run.
#[test]
fn a_runs_checks_and_measures_show_beside_the_table_they_check() {
    let (_held, _root) = isolate("checks_and_measures");
    let dir = tempfile::TempDir::new().expect("a Protocol folder");
    let db = tempfile::TempDir::new().expect("temp db dir");
    write_checked_protocol(dir.path(), "code,label\nA,Alpha\nB,Beta\nC,Gamma\n");
    let first = run_pinned_arc(dir.path(), db.path(), &["run"]);
    assert!(
        first.status.success(),
        "the clean run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    // Records are listed newest first by modification time, at a second's
    // resolution on some file systems.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(
        dir.path().join("data/codes.csv"),
        "code,label\nA,Alpha\nB,\nC,Gamma\nC,Gamma again\nD,Delta\n",
    )
    .expect("the second run's codes");
    let second = run_pinned_arc(dir.path(), db.path(), &["run"]);
    assert_eq!(
        second.status.code(),
        Some(2),
        "the second run should fail its error check:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );

    trust::Store::current()
        .trust(dir.path())
        .expect("trust the Protocol");
    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());
    let model = win.app.protocol_model();

    // Each check's spine row says how it fared, and the measure's what it took.
    let outputs: BTreeMap<String, Option<String>> = model
        .spine()
        .into_iter()
        .filter(|row| row.role == SpineRole::Step)
        .map(|row| (row.label, row.output))
        .collect();
    assert_eq!(outputs["blank_label"].as_deref(), Some("warned, 1 row"));
    assert_eq!(outputs["unique"].as_deref(), Some("failed, 1 row"));
    assert_eq!(outputs["size"].as_deref(), Some("1 measure"));

    // Problems lists both, each leading with its risk and carrying its rows.
    let problems = model.problems();
    let said: Vec<(&str, &str)> = problems
        .iter()
        .map(|p| (p.step.as_str(), p.message.as_str()))
        .collect();
    assert_eq!(
        said,
        [
            (
                "blank_label",
                "warned, 1 row: a code with no label publishes a key nobody can read"
            ),
            (
                "unique",
                "failed, 1 row: a duplicated code publishes two meanings for one key"
            ),
        ]
    );
    let unique = problems[1].check.as_ref().expect("the check's record");
    assert_eq!(unique.sample_columns, ["code", "copies"]);
    assert_eq!(
        unique.sample,
        [vec![Some("C".to_string()), Some("2".to_string())]]
    );

    // Beside the table both read, the checks and the measures with their move.
    let codes = model
        .displayed_graph()
        .nodes
        .values()
        .find(|n| n.label == "codes")
        .map(|n| n.id.clone())
        .expect("the codes table");
    let checks: Vec<String> = model
        .checks_on(&codes)
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(checks, ["blank_label", "unique"]);
    let measures: Vec<(String, String, String)> = model
        .measures_on(&codes)
        .into_iter()
        .map(|m| (m.name.clone(), m.value_text(), m.change_text()))
        .collect();
    assert!(
        measures.contains(&(
            "table:codes.row_count".to_string(),
            "5".to_string(),
            "+2 (+66.7%)".to_string()
        )),
        "the table's own row count, against the clean run: {measures:?}"
    );
    assert!(
        measures.contains(&(
            "size.codes".to_string(),
            "5".to_string(),
            "+2 (+66.7%)".to_string()
        )),
        "the measure step's count, against the clean run: {measures:?}"
    );
}

const CHART_ORDERS_BY_ID: &str = "\
plot:
  - mark: dot
    data: { from: orders }
    x: order_id
    y: amount
";

const COMPOSED_ORDERS_DASHBOARD: &str = "\
vconcat:
  - chart: by_id
  - plot:
      - mark: barY
        data: { from: orders }
        x: customer
        y: amount
";

const INLINE_TWO_PLOT_ORDERS_DASHBOARD: &str = "\
vconcat:
  - plot:
      - mark: dot
        data: { from: orders }
        x: order_id
        y: amount
  - plot:
      - mark: barY
        data: { from: orders }
        x: customer
        y: amount
";

fn write_text(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().expect("a parent folder")).expect("create folder");
    std::fs::write(path, text).expect("write fixture file");
}

fn press_view_chart(win: &mut Window) {
    let modifiers = egui::Modifiers {
        command: true,
        alt: true,
        ..Default::default()
    };
    win.run_with(vec![egui::Event::Key {
        key: egui::Key::C,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }]);
    win.settle();
}

fn click_spine_asset(win: &mut Window, label: &str) {
    let rows = win.app.spine_rows().to_vec();
    let row = rows
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == label)
        .unwrap_or_else(|| {
            panic!(
                "no spine asset row named '{label}': {:?}",
                rows.iter()
                    .map(|r| format!("{:?} {}", r.role, r.label))
                    .collect::<Vec<_>>()
            )
        });
    win.click(row.rect.center());
}

#[test]
fn agent_protocol_with_composed_dashboard_auto_opens_on_dashboard_at_boot() {
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("agent_protocol_auto_opens_dashboard");
    let dir = ran_create_then_upsert();
    write_text(dir.path(), "charts/by_id.yaml", CHART_ORDERS_BY_ID);
    write_text(
        dir.path(),
        "dashboards/overview.yaml",
        COMPOSED_ORDERS_DASHBOARD,
    );
    trust::Store::current()
        .trust(dir.path())
        .expect("trust fixture");
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    let expected_chart = "dashboard.create_then_upsert.overview".to_string();
    let expected_table = "asset.create_then_upsert.orders".to_string();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: expected_chart.clone(),
            table: expected_table,
        },
        "an agent-authored Protocol with dashboards/ must auto-open onto its composed dashboard"
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&expected_chart));
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .expect("chart doc must name the opened dashboard file");
    assert!(
        spec.ends_with("dashboards/overview.yaml"),
        "expected dashboards/overview.yaml, got {}",
        spec.display()
    );
    assert_eq!(
        win.app.chart_doc().composed.plots.len(),
        2,
        "composed dashboard YAML must render both of its plots rather than falling back to the auto-generated page"
    );
    assert!(
        win.app.chart_doc().drawn_over.is_some(),
        "auto-opened dashboard must carry DrawnOver bindings for watcher reloads and Save"
    );
    assert_eq!(
        snapshot_folder(dir.path()),
        before,
        "opening an agent-authored Protocol must not write into its folder"
    );
}

#[test]
fn agent_protocol_with_charts_only_auto_opens_chart_at_boot() {
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("agent_protocol_auto_opens_chart");
    let dir = ran_create_then_upsert();
    write_text(dir.path(), "charts/by_id.yaml", CHART_ORDERS_BY_ID);
    trust::Store::current()
        .trust(dir.path())
        .expect("trust fixture");
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    let expected_chart = "chart.create_then_upsert.by_id".to_string();
    let expected_table = "asset.create_then_upsert.orders".to_string();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: expected_chart.clone(),
            table: expected_table.clone(),
        }
    );
    assert_eq!(win.app.protocol_model().held_chart(), Some(&expected_chart));
    assert_eq!(
        win.app.protocol_model().charts_reading(&expected_table),
        vec![expected_chart]
    );
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .as_ref()
        .expect("chart doc must name the opened chart file");
    assert!(
        spec.ends_with("charts/by_id.yaml"),
        "expected charts/by_id.yaml, got {}",
        spec.display()
    );
    assert_eq!(win.app.chart_doc().composed.plots.len(), 1);
    assert_eq!(snapshot_folder(dir.path()), before);
}

#[test]
fn unrun_agent_protocol_with_dashboard_lands_on_graph_without_error() {
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("unrun_agent_protocol_lands_on_graph");
    let dir = hand_written::fixture("create_then_upsert");
    write_text(
        dir.path(),
        "dashboards/overview.yaml",
        INLINE_TWO_PLOT_ORDERS_DASHBOARD,
    );
    trust::Store::current()
        .trust(dir.path())
        .expect("trust fixture");
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
    assert_eq!(win.held_table(), None);
    assert_eq!(snapshot_folder(dir.path()), before);
}

#[test]
fn view_chart_and_spine_click_from_protocol_graph_open_dashboard_without_grid_first() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("view_chart_from_graph_without_grid");
    let dir = ran_create_then_upsert();
    write_text(dir.path(), "charts/by_id.yaml", CHART_ORDERS_BY_ID);
    write_text(
        dir.path(),
        "dashboards/overview.yaml",
        COMPOSED_ORDERS_DASHBOARD,
    );
    trust::Store::current()
        .trust(dir.path())
        .expect("trust fixture");
    let expected_chart = "dashboard.create_then_upsert.overview".to_string();
    let expected_table = "asset.create_then_upsert.orders".to_string();

    // Case 1: View -> Chart (Option-Cmd-C) with `overview` selected on the Protocol Graph
    // and no table held yet.
    {
        let duckdb = run::reading_duckdb();
        let inputs =
            brightfield_shell::protocol::load_protocol_through_arc(dir.path(), duckdb.as_deref())
                .expect("protocol loads through arc");
        let boot = Boot::protocol(inputs, Flow::Vertical, Some(expected_chart.clone()));
        let mut win = Window {
            app: MeridianApp::headless(boot, Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.settle();
        assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
        assert_eq!(win.held_table(), None);

        press_view_chart(&mut win);

        assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
        assert_eq!(
            win.app.canvas_holds(),
            &CanvasHolds::Dashboard {
                node: expected_chart.clone(),
                table: expected_table.clone(),
            },
            "View -> Chart from the Protocol Graph must open the dashboard without opening Grid first"
        );
        assert_eq!(win.held_table().as_deref(), Some("orders"));
        assert_eq!(win.app.protocol_model().held_chart(), Some(&expected_chart));
        let spec = win
            .app
            .chart_doc()
            .spec_path
            .as_ref()
            .expect("opened dashboard must set spec_path");
        assert!(
            spec.ends_with("dashboards/overview.yaml"),
            "{}",
            spec.display()
        );
        assert_eq!(win.app.chart_doc().composed.plots.len(), 2);
    }

    // Case 2: Clicking the `overview` row directly in the spine from the Protocol Graph
    // with no table held yet.
    {
        let duckdb = run::reading_duckdb();
        let inputs =
            brightfield_shell::protocol::load_protocol_through_arc(dir.path(), duckdb.as_deref())
                .expect("protocol loads through arc");
        let boot = Boot::protocol(inputs, Flow::Vertical, None);
        let mut win = Window {
            app: MeridianApp::headless(boot, Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.settle();
        assert_eq!(win.app.canvas_holds(), &CanvasHolds::Graph);
        assert_eq!(win.held_table(), None);

        click_spine_asset(&mut win, "overview");

        assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
        assert_eq!(
            win.app.canvas_holds(),
            &CanvasHolds::Dashboard {
                node: expected_chart.clone(),
                table: expected_table,
            },
            "clicking a dashboard row in the spine from the Graph must open it directly"
        );
        assert_eq!(win.app.chart_doc().composed.plots.len(), 2);
    }
}

#[test]
fn grid_then_view_chart_opens_composed_dashboard_yaml_not_auto_generated_page() {
    use brightfield_protocol::layout::Flow;
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("grid_then_view_chart_opens_yaml");
    for (name, rel_path) in [
        ("overview", "dashboards/overview.yaml"),
        ("orders", "dashboards/orders.yaml"),
    ] {
        let dir = ran_create_then_upsert();
        write_text(dir.path(), rel_path, INLINE_TWO_PLOT_ORDERS_DASHBOARD);
        trust::Store::current()
            .trust(dir.path())
            .expect("trust fixture");

        let duckdb = run::reading_duckdb();
        let inputs =
            brightfield_shell::protocol::load_protocol_through_arc(dir.path(), duckdb.as_deref())
                .expect("protocol loads through arc");
        let boot = Boot::protocol(inputs, Flow::Vertical, None);
        let mut win = Window {
            app: MeridianApp::headless(boot, Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.settle();

        // First open the table in Grid (populating model.source() via take_run_table).
        win.show_grid_of("orders");
        assert_eq!(win.held_table().as_deref(), Some("orders"), "{name}");
        assert_eq!(
            win.app.protocol_model().held_chart(),
            None,
            "holding a table via Grid must not claim the unread authored dashboard {name} is held"
        );
        assert!(
            win.error_banners().is_empty(),
            "{name}: {:?}",
            win.error_banners()
        );

        // Then trigger View -> Chart (Option-Cmd-C).
        press_view_chart(&mut win);

        let expected_chart = format!("dashboard.create_then_upsert.{name}");
        let expected_table = "asset.create_then_upsert.orders".to_string();
        assert!(
            win.error_banners().is_empty(),
            "{name}: {:?}",
            win.error_banners()
        );
        assert_eq!(
            win.app.canvas_holds(),
            &CanvasHolds::Dashboard {
                node: expected_chart.clone(),
                table: expected_table,
            },
            "{name}: View -> Chart after Grid must open the authored dashboard"
        );
        assert_eq!(
            win.app.protocol_model().held_chart(),
            Some(&expected_chart),
            "{name}"
        );
        let spec = win
            .app
            .chart_doc()
            .spec_path
            .as_ref()
            .expect("opened dashboard must point at its YAML file");
        assert!(
            spec.ends_with(rel_path),
            "{name}: expected {rel_path}, got {}",
            spec.display()
        );
        assert_eq!(
            win.app.chart_doc().composed.plots.len(),
            2,
            "{name}: must draw the composed YAML file rather than the auto-generated page"
        );
    }
}

#[test]
fn agent_protocol_multi_table_dashboard_auto_opens_without_writing_into_protocol_folder() {
    use brightfield_shell::window::CanvasHolds;

    let (_held, _root) = isolate("agent_protocol_multi_table_auto_open");
    let dir = hand_written::fixture("several_statements");
    let out = run_pinned_arc(dir.path(), &arc_db_dir(), &["run"]);
    assert!(
        out.status.success(),
        "pinned arc run failed on several_statements:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    write_text(
        dir.path(),
        "dashboards/overview.yaml",
        "\
vconcat:
  - plot:
      - mark: barY
        data: { from: order_summary }
        x: region
        y: amount
  - plot:
      - mark: dot
        data: { from: orders }
        x: order_id
        y: amount
",
    );
    trust::Store::current()
        .trust(dir.path())
        .expect("trust fixture");
    let before = snapshot_folder(dir.path());

    let mut win = Window::new();
    win.settle();
    win.open_protocol(dir.path());

    assert!(win.error_banners().is_empty(), "{:?}", win.error_banners());
    let expected_chart = "dashboard.several_statements.overview".to_string();
    assert!(
        matches!(
            win.app.canvas_holds(),
            CanvasHolds::Dashboard { node, .. } if node == &expected_chart
        ),
        "expected multi-table dashboard on canvas, got {:?}",
        win.app.canvas_holds()
    );
    assert_eq!(win.app.chart_doc().composed.plots.len(), 2);
    assert_eq!(
        snapshot_folder(dir.path()),
        before,
        "multi-table auto-open must copy other tables into the temp folder, never into dir/.grid/"
    );
}
