//! The data-changed banner's reload action: it re-reads the file, falls back
//! to the view exactly as a fresh open would once the file no longer fits the
//! copy threshold, and refuses to race a remote fetch that is still landing.
//!
//! `MeridianApp::reload_data_file` is deliberately a re-run of the ordinary
//! open on the same path rather than a second, patched-in-place mechanism —
//! see its doc comment in `crates/brightfield-shell/src/window/open.rs` for
//! why a materialised source cannot be safely re-copied onto itself. So the
//! tests here compare what reload
//! produces against what [`data_file::open_traced`] produces on the same
//! file, the same way `open_materialise.rs` compares its own two branches,
//! rather than asserting on any one tile's exact shape.

use std::fs;
use std::path::{Path, PathBuf};

use arrow::util::pretty::pretty_format_batches;
use brightfield_engine::coordinator::Coordinator;
use brightfield_shell::data_file::{self, OpenOptions, MATERIALISE_UNDER_BYTES};
use brightfield_shell::design::Mode;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};

// ---------------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------------

/// A window under test, and one `egui::Context` for its whole life — the
/// shape `status_rail.rs` and `remote_start.rs` both use.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
}

impl Window {
    fn open(boot: Boot) -> Self {
        Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0)),
        }
    }

    fn settle(&mut self) {
        for _ in 0..2 {
            let raw = egui::RawInput {
                screen_rect: Some(self.screen),
                ..Default::default()
            };
            let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        }
    }
}

/// Every mark's result set, pretty-printed and concatenated in mark order —
/// the same device `open_materialise.rs::drawn_rows` reads a picture through,
/// because a difference has to be readable rather than a diff of two vectors
/// of Arrow batches.
fn marks_text(coordinator: &mut Coordinator) -> String {
    let marks = coordinator.session().mark_count();
    let mut out = String::new();
    for index in 0..marks {
        let batches = coordinator
            .session_mut()
            .execute_mark(index)
            .unwrap_or_else(|e| panic!("mark {index}: {e}"));
        out.push_str(
            &pretty_format_batches(&batches)
                .unwrap_or_else(|e| panic!("mark {index}: {e}"))
                .to_string(),
        );
    }
    out
}

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("bf-reload-{}", std::process::id()))
        .join(test);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

// ---------------------------------------------------------------------------
// AC1 — the reload reads the edit
// ---------------------------------------------------------------------------

/// A small fixture with a bounded measure, a wide measure, a label category
/// and a timestamp — the same shape `open_materialise.rs::fixture` uses,
/// which is committed there as producing a histogram, ranked bars and time
/// bars. `marker`, when given, is one extra row with that label, standing in
/// for an edit made beside the running app.
fn write_dashboard_fixture(path: &Path, rows: u64, marker: Option<&str>) {
    let mut buf = String::from("bounded,wide,label,at\n");
    for i in 0..rows {
        let bounded = (i * 11 + 7) % 12;
        let wide = f64::from(u32::try_from((i * 17 + 3) % 1000).expect("bounded above")) / 10.0;
        let label = ["alpha", "beta", "gamma"][(i % 3) as usize];
        let secs = i % 60;
        buf.push_str(&format!(
            "{bounded}.0,{wide},{label},2020-01-01 00:00:{secs:02}\n"
        ));
    }
    if let Some(marker) = marker {
        buf.push_str(&format!("5.0,42.0,{marker},2020-01-01 00:05:00\n"));
    }
    fs::write(path, buf).expect("write fixture");
}

/// **Taking the reload action re-reads the file, and lands exactly where a
/// fresh open of the edited file would.**
///
/// The fixture is rewritten between the first open and the reload — the
/// stand-in for an analyst editing the CSV beside the app — and the test
/// reads the picture through a real mark both times, comparing three points:
/// the reload changed what marks draw at all (it is not silently serving the
/// same rows), and what it lands on is identical to a brand new
/// `data_file::open` of the same, now-edited, file.
#[test]
fn reloading_reads_the_edit_on_disk_like_a_fresh_open_would() {
    let dir = scratch("ac1");
    let path = dir.join("rows.csv");
    write_dashboard_fixture(&path, 40, None);
    let chosen = path.to_string_lossy().into_owned();

    let mut w = Window::open(Boot::data_file(&chosen).expect("the fixture opens"));
    w.settle();
    let before = marks_text(
        w.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("a data-file open leaves a live session"),
    );

    // The edit: rewritten with one row this fixture never had before.
    write_dashboard_fixture(&path, 40, Some("zzz_marker_row"));

    let ctx = w.ctx.clone();
    w.app.reload_data_file(&ctx);
    w.settle();
    let after_reload = marks_text(
        w.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("the reload leaves a live session too"),
    );

    assert_ne!(
        before, after_reload,
        "every mark drew the same rows after the reload as before the edit — \
         the reload did not read the file again"
    );

    let (mut fresh, _trace) = data_file::open_traced(&chosen, &OpenOptions::default())
        .expect("a fresh open of the edited file");
    let via_fresh_open = marks_text(fresh.live.coordinator());

    assert_eq!(
        after_reload, via_fresh_open,
        "reload's marks differ from a fresh open of the same edited file — \
         reload did not land where an ordinary open of this file lands"
    );
}

// ---------------------------------------------------------------------------
// AC2 — an edit that crosses the copy threshold falls back to the view
// ---------------------------------------------------------------------------

/// A 200-character label padded with `y`, cycling through seven values — the
/// same shape `open_materialise.rs::sized_csv` writes, so a row is a fixed
/// 205 bytes and a row count converts to a byte count by arithmetic rather
/// than a stat.
fn padded_label(i: u64) -> String {
    let core = format!("x{}", i % 7);
    format!("{}{core}", "y".repeat(200 - core.len()))
}

fn write_sized_csv(path: &Path, rows: u64) {
    let mut buf = String::with_capacity(12 + 205 * usize::try_from(rows).unwrap_or(usize::MAX));
    buf.push_str("label,value\n");
    for i in 0..rows {
        buf.push_str(&format!("{},{:03}\n", padded_label(i), i % 97));
    }
    fs::write(path, buf).expect("write fixture");
}

/// **An edit that pushes the file over the copy threshold falls back to the
/// view on reload, exactly as an ordinary open of that file would.**
///
/// The file opens small enough to be copied, is then rewritten larger than
/// [`MATERIALISE_UNDER_BYTES`] on disk — over the line `data_file::open`
/// declines to even attempt a copy past — and reload is taken. The test
/// reads what reload landed on against a direct `data_file::open_traced` of
/// the same grown file for equality, and — the vacuity guard — confirms that
/// direct open really did take the un-materialised branch, so the equality
/// above is evidence about the fallback and not about two routes agreeing on
/// nothing in particular.
#[test]
fn an_edit_over_the_copy_threshold_falls_back_to_the_view_on_reload() {
    let dir = scratch("ac2");
    let path = dir.join("data.csv");
    let over_rows = MATERIALISE_UNDER_BYTES.div_ceil(205) + 2_000;
    let under_rows = over_rows / 20;
    write_sized_csv(&path, under_rows);
    let chosen = path.to_string_lossy().into_owned();

    let mut w = Window::open(Boot::data_file(&chosen).expect("the small fixture opens"));
    w.settle();
    assert!(
        !w.app.chart_doc().composed.plots.is_empty(),
        "the small fixture drew nothing, so this test has no picture to lose \
         once the file grows"
    );

    // The edit: rewritten large enough to cross the on-disk threshold.
    write_sized_csv(&path, over_rows);
    let grown = fs::metadata(&path).expect("stat the grown fixture").len();
    assert!(
        grown > MATERIALISE_UNDER_BYTES,
        "the grown fixture is {grown} bytes, not over the \
         {MATERIALISE_UNDER_BYTES}-byte threshold this test means to cross"
    );

    let ctx = w.ctx.clone();
    w.app.reload_data_file(&ctx);
    w.settle();
    assert!(
        !w.app.chart_doc().composed.plots.is_empty(),
        "the reload of the grown file drew no picture — it did not fall \
         back to the view, it failed"
    );
    assert!(
        w.app.chart_doc().composed.mark_faults.is_empty(),
        "the reload of the grown file reported mark faults: {:?}",
        w.app.chart_doc().composed.mark_faults
    );
    let via_reload = marks_text(
        w.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("the reload leaves a live session"),
    );

    let (mut fresh, trace) = data_file::open_traced(&chosen, &OpenOptions::default())
        .expect("a fresh open of the grown file");
    assert!(
        !trace.materialised,
        "a fresh open of the grown file was still materialised, so it is not \
         over the threshold this test relies on and proves nothing about the \
         fallback branch"
    );
    let via_fresh_open = marks_text(fresh.live.coordinator());

    assert_eq!(
        via_reload, via_fresh_open,
        "reload's marks differ from a fresh open of the same grown file — \
         reload did not fall back to the view the way a fresh open does"
    );
}

// ---------------------------------------------------------------------------
// AC3 — a reload does not race an outstanding remote fetch
// ---------------------------------------------------------------------------

/// A spec naming one remote `file:` source — `.invalid` per RFC 2606, so it
/// can never resolve. `MeridianApp::open_remote_start` only reads this string
/// to decide whether a fetch is fetchable and to latch the pending state; it
/// does not connect until a second frame is drawn, which this test never
/// draws — see its doc comment in
/// `crates/brightfield-shell/src/window/start.rs`.
fn spec_naming_a_remote_source(url: &str) -> String {
    format!(
        "data:\n  t:\n    file: \"{url}\"\nplot:\n  - mark: rectY\n    \
         data: {{ from: t }}\n    x: {{ bin: v }}\n    y: {{ count: }}\n\
         width: 640\nheight: 400\n"
    )
}

/// **A reload does not run while a remote start's own fetch is still
/// outstanding.**
///
/// `open_remote_start` latches [`MeridianApp::fetching_start`] in the same
/// frame, before any worker exists, which is what lets this test drive the
/// overlap without a network connection: the fetch is outstanding and
/// still unresolved, exactly the window `reload_data_file`'s guard
/// exists for. It does not touch the chart document at all, so a real
/// data-file document is opened first and its marks are read back
/// unchanged after the refused reload — a window with nothing open would
/// let a *missing* guard hide behind reload's separate "nothing to reload"
/// no-op instead of behind the fetch guard this test means to pin.
#[test]
fn reload_refuses_while_a_remote_fetch_is_outstanding() {
    let dir = scratch("ac3");
    let path = dir.join("rows.csv");
    write_dashboard_fixture(&path, 40, None);
    let chosen = path.to_string_lossy().into_owned();

    let mut w = Window::open(Boot::data_file(&chosen).expect("the fixture opens"));
    w.settle();
    let before = marks_text(
        w.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("a data-file open leaves a live session"),
    );

    let ctx = w.ctx.clone();
    let latched = w.app.open_remote_start(
        &ctx,
        "reload-guard-probe",
        &spec_naming_a_remote_source("https://example.invalid/data.csv"),
    );
    assert!(
        latched,
        "the spec named no fetchable source, so no fetch was latched and \
         this test is about nothing"
    );
    assert!(
        w.app.fetching_start().is_some(),
        "the fetch is not outstanding, so there is nothing here for reload \
         to refuse"
    );

    w.app.reload_data_file(&ctx);

    assert!(
        w.app.fetching_start().is_some(),
        "reload cleared the outstanding fetch instead of refusing to race it"
    );
    let after = marks_text(
        w.app
            .chart_doc_mut()
            .live_coordinator()
            .expect("reload must not have replaced the document"),
    );
    assert_eq!(
        before, after,
        "reload changed the open document's marks while a remote fetch was \
         still outstanding — it raced the fetch instead of refusing"
    );
}

// ---------------------------------------------------------------------------
// Multi-table own-files Protocol reload
// ---------------------------------------------------------------------------

mod multi_table {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    use crate::support::harness::{button, runner};
    use brightfield_keys::Availability;
    use brightfield_ossie::{DecidedBy, Edit, Model};
    use brightfield_render::model_scene::Selection;
    use brightfield_shell::data_file::{self, Opened};
    use brightfield_shell::design::Mode;
    use brightfield_shell::menu_bar::MenuHost;
    use brightfield_shell::model_pane::{ModelPane, ModelView};
    use brightfield_shell::own_files::{self, OwnProtocol};
    use brightfield_shell::startup::default_layout;
    use brightfield_shell::window::{Boot, MeridianApp};

    fn multi_scratch() -> &'static Path {
        static ROOT: OnceLock<PathBuf> = OnceLock::new();
        ROOT.get_or_init(|| {
            let root = std::env::temp_dir().join(format!("bf-reload-multi-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for sub in ["config", "history", "db", "protocols", "inputs"] {
                fs::create_dir_all(root.join(sub)).expect("a scratch folder");
            }
            std::env::set_var(
                brightfield_shell::startup::CONFIG_DIR_VAR,
                root.join("config"),
            );
            std::env::set_var(
                brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
                root.join("protocols"),
            );
            std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
            std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
            root
        })
    }

    fn folder_lock() -> MutexGuard<'static, ()> {
        static OPENS: Mutex<()> = Mutex::new(());
        OPENS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    struct MultiFixture {
        protocol: OwnProtocol,
        countries_csv: PathBuf,
        cities_csv: PathBuf,
        join_name: String,
    }

    const DOWNSTREAM_STEP: &str = "cities_with_countries";

    /// Build a two-table own-files Protocol (`countries` + `world_cities`), a
    /// kept relationship between them in `model.ossie.yaml`, and a downstream
    /// join step (`cities_with_countries`) recorded in `arcform.yaml`.
    fn build_two_table_protocol(name: &str) -> MultiFixture {
        let input_dir = multi_scratch().join("inputs").join(name);
        let _ = fs::remove_dir_all(&input_dir);
        fs::create_dir_all(&input_dir).expect("input dir");

        let countries_csv = input_dir.join("countries.csv");
        let cities_csv = input_dir.join("world_cities.csv");
        fs::write(
            &countries_csv,
            "code,country_name\nAU,Australia\nJP,Japan\nNZ,New Zealand\n",
        )
        .expect("write countries.csv");
        fs::write(
            &cities_csv,
            "city,country_code,population\nSydney,AU,5312000\nMelbourne,AU,5078000\nTokyo,JP,13960000\n",
        )
        .expect("write world_cities.csv");

        let opened = {
            let _held = folder_lock();
            data_file::open_any(&input_dir, &runner()).expect("two-table folder opens")
        };
        let Opened::Model(protocol) = opened else {
            panic!("two CSV files must open as a multi-table model Protocol");
        };

        // Ensure a kept relationship exists between world_cities and countries.
        let mut pane = ModelPane::open(protocol.clone(), runner()).expect("model reads");
        let join_name = ensure_join(&mut pane.model);
        pane.save_model(pane.model.clone())
            .expect("model with join saves and runs");

        // Record a downstream join step in `arcform.yaml` and run it.
        let step_rel = "models/03_cities_with_countries.sql";
        fs::write(
            protocol.dir.join(step_rel),
            "CREATE OR REPLACE TABLE cities_with_countries AS \
             SELECT w.city, w.country_code, c.country_name, w.population \
             FROM world_cities w JOIN countries c ON w.country_code = c.code;\n",
        )
        .expect("write downstream join step sql");

        let manifest_path = protocol.dir.join("arcform.yaml");
        let manifest_text = fs::read_to_string(&manifest_path).expect("read manifest");
        let mut manifest: serde_yaml::Value =
            serde_yaml::from_str(&manifest_text).expect("parse manifest");
        let steps = manifest
            .get_mut("steps")
            .and_then(serde_yaml::Value::as_sequence_mut)
            .expect("manifest steps");
        steps.push(
            serde_yaml::from_str(&format!(
                "name: {DOWNSTREAM_STEP}\nsql: {step_rel}\nproduces:\n  - {DOWNSTREAM_STEP}\n"
            ))
            .expect("step yaml"),
        );
        fs::write(
            &manifest_path,
            serde_yaml::to_string(&manifest).expect("serialise manifest"),
        )
        .expect("write manifest");

        own_files::run_loads(&protocol, &runner()).expect("downstream join step runs");

        MultiFixture {
            protocol,
            countries_csv,
            cities_csv,
            join_name,
        }
    }

    fn ensure_join(model: &mut Model) -> String {
        if let Some(existing) = model.relationships.first_mut() {
            existing.meta.decided_by = DecidedBy::Analyst;
            return existing.name.clone();
        }
        *model = brightfield_ossie::apply(
            model,
            &Edit::AddJoin {
                from: "world_cities".to_string(),
                from_columns: vec!["country_code".to_string()],
                to: "countries".to_string(),
                to_columns: vec!["code".to_string()],
            },
        )
        .expect("join between world_cities and countries applies");
        model
            .relationships
            .first()
            .expect("added relationship")
            .name
            .clone()
    }

    fn manifest_step_names(dir: &Path) -> Vec<String> {
        let text = fs::read_to_string(dir.join("arcform.yaml")).expect("read manifest");
        let manifest: serde_yaml::Value = serde_yaml::from_str(&text).expect("parse manifest");
        manifest
            .get("steps")
            .and_then(serde_yaml::Value::as_sequence)
            .expect("steps sequence")
            .iter()
            .filter_map(|s| s.get("name").and_then(serde_yaml::Value::as_str))
            .map(str::to_string)
            .collect()
    }

    fn duckdb_row_count(dir: &Path, table: &str) -> i64 {
        let db = arc::spec::protocol_db_path(dir).expect("protocol db path");
        let conn = duckdb::Connection::open_with_flags(
            &db,
            duckdb::Config::default()
                .access_mode(duckdb::AccessMode::ReadOnly)
                .expect("read-only config"),
        )
        .expect("open protocol db");
        conn.query_row(&format!("SELECT count(*) FROM \"{table}\""), [], |row| {
            row.get(0)
        })
        .expect("count rows")
    }

    fn open_harness(protocol: OwnProtocol) -> egui_kittest::Harness<'static, MeridianApp> {
        let mut app =
            MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(runner()));
        app.set_menu_host(MenuHost::Mark);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1440.0, 900.0))
            .build_ui_state(|ui, app: &mut MeridianApp| app.draw(ui), app);
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .adopt_own_protocol(&ctx, protocol)
            .expect("multi-table Protocol adopts");
        harness.step();
        harness.step();
        harness
    }

    fn rows_shown(app: &MeridianApp) -> u64 {
        app.protocol_model()
            .source()
            .and_then(|s| s.columns.first())
            .map_or(0, |c| c.rows)
    }

    fn columns_shown(app: &MeridianApp) -> Vec<String> {
        app.protocol_model()
            .source()
            .map(|s| s.columns.iter().map(|c| c.column.clone()).collect())
            .unwrap_or_default()
    }

    fn click_pos(harness: &mut egui_kittest::Harness<'static, MeridianApp>, pos: egui::Pos2) {
        harness
            .input_mut()
            .events
            .push(egui::Event::PointerMoved(pos));
        harness.step();
        harness.input_mut().events.push(button(pos, true));
        harness.step();
        harness.input_mut().events.push(button(pos, false));
        harness.step();
        harness.step();
    }

    /// Trigger `Protocol -> Reload data` through the title-band mark menu.
    fn click_protocol_reload_data(harness: &mut egui_kittest::Harness<'static, MeridianApp>) {
        let mark = harness
            .state()
            .mark_rect()
            .expect("title band drew the mark");
        click_pos(harness, mark.center());

        let protocol_menu = harness
            .state()
            .mark_menu_drawn()
            .iter()
            .find(|row| row.menu == "Protocol" && row.longname.is_none())
            .expect("Protocol menu is drawn")
            .rect;
        click_pos(harness, protocol_menu.center());

        let reload_row = harness
            .state()
            .mark_menu_drawn()
            .iter()
            .find(|row| row.menu == "Protocol" && row.longname == Some("reload-data"))
            .expect("Protocol -> Reload data row is drawn")
            .rect;
        click_pos(harness, reload_row.center());
    }

    #[test]
    fn protocol_reload_data_from_table_grid_preserves_multi_table_protocol() {
        let fixture = build_two_table_protocol("from_table_grid");
        let dir = fixture.protocol.dir.clone();
        assert_eq!(duckdb_row_count(&dir, DOWNSTREAM_STEP), 3);

        let mut harness = open_harness(fixture.protocol);
        let ctx = harness.ctx.clone();

        // Open `world_cities` in the grid, matching the workflow where a table
        // of the multi-table Protocol is on canvas over the waiting Model pane.
        assert!(
            harness
                .state_mut()
                .open_model_in_grid(&ctx, &Selection::Dataset("world_cities".to_string())),
            "world_cities opens in grid"
        );
        harness.step();
        harness.step();
        assert!(harness.state().is_model_behind_grid());
        assert_eq!(harness.state().model_grid_table(), Some("world_cities"));

        // Edit `world_cities.csv` on disk to add a fourth city and a new column.
        fs::write(
            &fixture.cities_csv,
            "city,country_code,population,hemisphere\n\
             Sydney,AU,5312000,South\n\
             Melbourne,AU,5078000,South\n\
             Tokyo,JP,13960000,North\n\
             Auckland,NZ,1657000,South\n",
        )
        .expect("update world_cities.csv");

        // Choose `Protocol -> Reload data` through the menu.
        click_protocol_reload_data(&mut harness);

        // The multi-table Protocol must stay open — not replaced by a standalone
        // `world_cities.parquet` single-table dashboard.
        assert_eq!(
            harness.state().open_protocol_dir(),
            Some(dir.clone()),
            "multi-table Protocol directory must remain open"
        );
        assert!(
            harness.state().own_protocol().is_none(),
            "must not downgrade to a single-source own_protocol"
        );
        assert!(
            harness.state().is_model_behind_grid(),
            "Model pane must remain behind the reopened table grid"
        );
        assert_eq!(
            harness.state().model_grid_table(),
            Some("world_cities"),
            "active table grid must remain world_cities"
        );
        assert!(
            harness.state().notifications().iter().next().is_none(),
            "no error banners after reload: {:?}",
            harness
                .state()
                .notifications()
                .iter()
                .map(|n| (&n.title, &n.body))
                .collect::<Vec<_>>()
        );

        // Both source tables and the model relationship are preserved.
        let pane = harness
            .state()
            .model_pane()
            .expect("model pane must remain present");
        let source_names: Vec<&str> = pane
            .protocol
            .sources
            .tables
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert!(
            source_names.contains(&"countries") && source_names.contains(&"world_cities"),
            "both source tables must remain: {source_names:?}"
        );
        let dataset_names: Vec<&str> = pane
            .model
            .datasets
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert!(
            dataset_names.contains(&"countries") && dataset_names.contains(&"world_cities"),
            "both model datasets must remain: {dataset_names:?}"
        );
        assert!(
            pane.model
                .relationships
                .iter()
                .any(|r| r.name == fixture.join_name),
            "model relationship must remain: {:?}",
            pane.model.relationships
        );

        // Reloaded table reflects the edited CSV rows and added column.
        assert_eq!(
            rows_shown(harness.state()),
            4,
            "reloaded world_cities grid must show the 4 rows on disk"
        );
        let grid_cols = columns_shown(harness.state());
        assert!(
            grid_cols.iter().any(|c| c == "hemisphere"),
            "newly added CSV column must appear after reload: {grid_cols:?}"
        );

        // Downstream join step is preserved in `arcform.yaml`, in the spine,
        // and re-executed over the reloaded data in DuckDB.
        let steps = manifest_step_names(&dir);
        assert!(
            steps.iter().any(|s| s == DOWNSTREAM_STEP),
            "downstream join step must remain in arcform.yaml: {steps:?}"
        );
        assert_eq!(
            duckdb_row_count(&dir, DOWNSTREAM_STEP),
            4,
            "downstream join step must re-run over the 4 reloaded cities"
        );
        let spine_labels: Vec<String> = harness
            .state()
            .model_spine_rows()
            .expect("model spine built")
            .into_iter()
            .map(|r| r.label)
            .collect();
        assert!(
            spine_labels.iter().any(|l| l.contains(DOWNSTREAM_STEP)),
            "downstream join step must remain on the spine: {spine_labels:?}"
        );

        // Returning to the Model view draws the Model diagram with both tables intact.
        assert!(harness.state_mut().back_to_model());
        harness.step();
        harness.step();
        let pane = harness.state().model_pane().expect("model pane shown");
        assert_eq!(pane.view, ModelView::Diagram);
        assert!(
            pane.drawn().diagram.is_some(),
            "Model diagram must still render after reload"
        );
        assert_eq!(pane.layout().cards.len(), 2);
    }

    #[test]
    fn protocol_reload_data_from_model_diagram_reloads_and_preserves_protocol() {
        let fixture = build_two_table_protocol("from_model_diagram");
        let dir = fixture.protocol.dir.clone();

        let mut harness = open_harness(fixture.protocol);
        assert!(harness.state().model_pane().is_some());
        assert!(!harness.state().is_model_behind_grid());
        assert_eq!(
            harness.state().availability_of("reload-data"),
            Some(Availability::Available),
            "Reload data must be available on the Model pane"
        );

        // The open selected the ribbon's Model tab; the analyst moves it to Publish, and a reload
        // is no new open, so it keeps that tab. The second press puts the dropped row away.
        let publish =
            brightfield_shell::ribbon::RibbonPick::Stage(brightfield_keys::ribbon::Stage::Publish);
        let tab = harness
            .state()
            .ribbon_tab_rects()
            .iter()
            .find(|(pick, _)| *pick == publish)
            .map(|(_, rect)| rect.center())
            .expect("the title band drew the Publish tab");
        click_pos(&mut harness, tab);
        click_pos(&mut harness, tab);
        assert_eq!(harness.state().ribbon().selected, publish);

        // Edit `countries.csv` and `world_cities.csv` on disk.
        fs::write(
            &fixture.countries_csv,
            "code,country_name\nAU,Australia\nJP,Japan\nNZ,New Zealand\nCA,Canada\n",
        )
        .expect("update countries.csv");
        fs::write(
            &fixture.cities_csv,
            "city,country_code,population\n\
             Sydney,AU,5312000\n\
             Melbourne,AU,5078000\n\
             Tokyo,JP,13960000\n\
             Toronto,CA,2794000\n",
        )
        .expect("update world_cities.csv");

        click_protocol_reload_data(&mut harness);

        assert_eq!(harness.state().open_protocol_dir(), Some(dir.clone()));
        assert!(!harness.state().is_model_behind_grid());
        assert_eq!(
            harness.state().ribbon().selected,
            publish,
            "the reload moved the ribbon off the tab the analyst left it on"
        );
        let pane = harness.state().model_pane().expect("model pane stays open");
        assert_eq!(pane.view, ModelView::Diagram);
        assert!(pane.drawn().diagram.is_some());
        assert_eq!(pane.protocol.sources.tables.len(), 2);
        assert_eq!(duckdb_row_count(&dir, "countries"), 4);
        assert_eq!(duckdb_row_count(&dir, "world_cities"), 4);
        assert_eq!(duckdb_row_count(&dir, DOWNSTREAM_STEP), 4);
        assert!(manifest_step_names(&dir)
            .iter()
            .any(|s| s == DOWNSTREAM_STEP));
    }

    #[test]
    fn protocol_reload_data_from_join_grid_preserves_multi_table_protocol() {
        let fixture = build_two_table_protocol("from_join_grid");
        let dir = fixture.protocol.dir.clone();

        let mut harness = open_harness(fixture.protocol);
        let ctx = harness.ctx.clone();
        assert!(
            harness
                .state_mut()
                .open_model_in_grid(&ctx, &Selection::Relationship(fixture.join_name.clone())),
            "join rows open in grid"
        );
        harness.step();
        harness.step();
        assert!(harness.state().is_model_behind_grid());
        assert_eq!(rows_shown(harness.state()), 3);

        fs::write(
            &fixture.cities_csv,
            "city,country_code,population\n\
             Sydney,AU,5312000\n\
             Melbourne,AU,5078000\n\
             Tokyo,JP,13960000\n\
             Wellington,NZ,215000\n",
        )
        .expect("update world_cities.csv");

        click_protocol_reload_data(&mut harness);

        assert_eq!(harness.state().open_protocol_dir(), Some(dir.clone()));
        assert!(harness.state().is_model_behind_grid());
        assert_eq!(rows_shown(harness.state()), 4);
        assert_eq!(duckdb_row_count(&dir, DOWNSTREAM_STEP), 4);
        assert!(harness.state_mut().back_to_model());
        harness.step();
        assert!(harness
            .state()
            .model_pane()
            .is_some_and(|p| p.drawn().diagram.is_some()));
    }

    #[test]
    fn failed_multi_table_reload_keeps_protocol_open_with_error_banner() {
        let fixture = build_two_table_protocol("failed_reload");
        let dir = fixture.protocol.dir.clone();

        let mut harness = open_harness(fixture.protocol);
        let ctx = harness.ctx.clone();
        assert!(harness
            .state_mut()
            .open_model_in_grid(&ctx, &Selection::Dataset("world_cities".to_string())));
        harness.step();

        // Remove one source CSV so reload fails.
        fs::remove_file(&fixture.countries_csv).expect("remove countries.csv");
        let manifest_before = fs::read(dir.join("arcform.yaml")).expect("read manifest");

        click_protocol_reload_data(&mut harness);

        assert_eq!(
            harness.state().open_protocol_dir(),
            Some(dir.clone()),
            "failed reload must not discard the multi-table Protocol"
        );
        assert!(harness.state().model_pane().is_some());
        assert!(harness.state().is_model_behind_grid());
        assert!(
            harness
                .state()
                .notifications()
                .iter()
                .any(|n| n.title.contains("Could not open")),
            "failed reload must raise a Protocol open error banner"
        );
        assert_eq!(
            fs::read(dir.join("arcform.yaml")).expect("read manifest after"),
            manifest_before,
            "failed reload must leave arcform.yaml untouched"
        );
    }

    #[test]
    fn removing_a_column_updates_model_prunes_primary_key_and_keeps_analyst_metadata() {
        let fixture = build_two_table_protocol("drop_column_sync");
        let dir = fixture.protocol.dir.clone();

        // Add an extra `region` column first and reload so it enters the model,
        // then mark `country_code` as analyst-decided and include `region` in `primary_key`.
        fs::write(
            &fixture.cities_csv,
            "city,country_code,population,region\n\
             Sydney,AU,5312000,NSW\n\
             Melbourne,AU,5078000,VIC\n\
             Tokyo,JP,13960000,Kanto\n",
        )
        .expect("add region column");

        let mut harness = open_harness(fixture.protocol);
        click_protocol_reload_data(&mut harness);

        let analyst_label = "geography.location.country_code".to_string();
        {
            let pane = harness.state_mut().model_pane_mut().expect("model pane");
            let mut model = pane.model.clone();
            let cities = model
                .datasets
                .iter_mut()
                .find(|d| d.name == "world_cities")
                .expect("world_cities dataset");
            assert!(
                cities.fields.iter().any(|f| f.name == "region"),
                "region column must be in model before removal"
            );
            cities.primary_key = vec!["city".to_string(), "region".to_string()];
            let cc = cities
                .fields
                .iter_mut()
                .find(|f| f.name == "country_code")
                .expect("country_code field");
            cc.meta.decided_by = DecidedBy::Analyst;
            cc.meta.finetype = Some(analyst_label.clone());
            pane.save_model(model).expect("save analyst model edits");
        }
        harness.step();

        // Remove `region` from `world_cities.csv` (the downstream join step does not read it).
        fs::write(
            &fixture.cities_csv,
            "city,country_code,population\n\
             Sydney,AU,5312000\n\
             Melbourne,AU,5078000\n\
             Tokyo,JP,13960000\n",
        )
        .expect("remove region column");

        click_protocol_reload_data(&mut harness);

        assert!(
            harness.state().notifications().iter().next().is_none(),
            "reload after dropping unused column must succeed: {:?}",
            harness
                .state()
                .notifications()
                .iter()
                .map(|n| (&n.title, &n.body))
                .collect::<Vec<_>>()
        );

        let pane = harness.state().model_pane().expect("model pane stays open");
        let cities = pane
            .model
            .datasets
            .iter()
            .find(|d| d.name == "world_cities")
            .expect("world_cities dataset");
        assert!(
            !cities.fields.iter().any(|f| f.name == "region"),
            "removed column must be dropped from model fields: {:?}",
            cities.fields
        );
        assert_eq!(
            cities.primary_key,
            vec!["city".to_string()],
            "removed column must be pruned from primary_key"
        );
        let cc = cities
            .fields
            .iter()
            .find(|f| f.name == "country_code")
            .expect("country_code field stays");
        assert_eq!(cc.meta.decided_by, DecidedBy::Analyst);
        assert_eq!(cc.meta.finetype.as_deref(), Some(analyst_label.as_str()));

        // Disk model agrees with in-memory pane model.
        let disk_text =
            fs::read_to_string(dir.join(brightfield_shell::discovery::MODEL_FILE)).expect("model");
        let disk_model = brightfield_ossie::read(&disk_text).expect("parse disk model");
        let disk_cities = disk_model
            .datasets
            .iter()
            .find(|d| d.name == "world_cities")
            .expect("world_cities on disk");
        assert!(!disk_cities.fields.iter().any(|f| f.name == "region"));
        assert_eq!(disk_cities.primary_key, vec!["city".to_string()]);
    }

    #[test]
    fn reload_with_post_write_run_failure_syncs_pane_to_written_model() {
        let fixture = build_two_table_protocol("post_write_run_failure");
        let dir = fixture.protocol.dir.clone();

        let mut harness = open_harness(fixture.protocol);
        let ctx = harness.ctx.clone();
        assert!(harness
            .state_mut()
            .open_model_in_grid(&ctx, &Selection::Dataset("world_cities".to_string())));
        harness.step();

        // Remove `population` from `world_cities.csv`: loads, model sync, and silver
        // rewrite succeed, then downstream `cities_with_countries` fails because it
        // still selects `w.population`.
        fs::write(
            &fixture.cities_csv,
            "city,country_code\nSydney,AU\nMelbourne,AU\nTokyo,JP\n",
        )
        .expect("drop population column");

        click_protocol_reload_data(&mut harness);

        assert_eq!(
            harness.state().open_protocol_dir(),
            Some(dir.clone()),
            "multi-table Protocol must stay open when downstream run fails"
        );
        assert!(
            harness
                .state()
                .notifications()
                .iter()
                .any(|n| n.title.contains("Could not open")),
            "post-write run failure must surface an error banner"
        );

        let disk_text =
            fs::read_to_string(dir.join(brightfield_shell::discovery::MODEL_FILE)).expect("model");
        let disk_model = brightfield_ossie::read(&disk_text).expect("parse disk model");
        let pane = harness.state().model_pane().expect("model pane stays open");
        let pane_cities = pane
            .model
            .datasets
            .iter()
            .find(|d| d.name == "world_cities")
            .expect("world_cities in pane");
        let disk_cities = disk_model
            .datasets
            .iter()
            .find(|d| d.name == "world_cities")
            .expect("world_cities on disk");

        assert!(
            !disk_cities.fields.iter().any(|f| f.name == "population"),
            "removed column must be dropped on disk"
        );
        assert!(
            !pane_cities.fields.iter().any(|f| f.name == "population"),
            "pane model must match model.ossie.yaml on disk instead of holding stale fields"
        );
        assert_eq!(
            pane_cities.fields, disk_cities.fields,
            "in-memory pane fields must agree with disk model"
        );
    }

    #[test]
    fn reload_during_full_discovery_pass_restarts_full_pass_on_reloaded_pane() {
        use brightfield_shell::discovery::{Cancel, Discovery, Pass};

        struct WaitingDiscovery;
        impl Discovery for WaitingDiscovery {
            fn discover(&self, _protocol: &OwnProtocol, _pass: Pass) -> Result<Model, String> {
                Err("unused".to_string())
            }

            fn discover_until(
                &self,
                _protocol: &OwnProtocol,
                _pass: Pass,
                cancel: &Cancel,
            ) -> Result<Model, String> {
                while !cancel.requested() {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err("cancelled".to_string())
            }
        }

        let fixture = build_two_table_protocol("during_discovery");
        let mut harness = open_harness(fixture.protocol);
        harness
            .state_mut()
            .model_pane_mut()
            .expect("model pane")
            .start_full_pass(WaitingDiscovery);
        assert!(
            harness
                .state()
                .model_pane()
                .is_some_and(ModelPane::discovering),
            "precondition: full discovery pass is running"
        );

        click_protocol_reload_data(&mut harness);

        assert!(
            harness
                .state()
                .model_pane()
                .is_some_and(ModelPane::discovering),
            "reloading while discovering must restart the full discovery pass on the reloaded pane"
        );
    }

    #[test]
    fn retyping_a_dovetail_column_on_disk_reloads_values_without_nulls() {
        let fixture = build_two_table_protocol("retype_dovetail_column");
        let dir = fixture.protocol.dir.clone();

        let mut harness = open_harness(fixture.protocol);
        {
            let pane = harness.state_mut().model_pane_mut().expect("model pane");
            let mut model = pane.model.clone();
            let cities = model
                .datasets
                .iter_mut()
                .find(|d| d.name == "world_cities")
                .expect("world_cities dataset");
            let pop = cities
                .fields
                .iter_mut()
                .find(|f| f.name == "population")
                .expect("population field");
            pop.meta.decided_by = DecidedBy::Dovetail;
            pop.meta.finetype = Some("representation.numeric.integer_number".to_string());
            pane.save_model(model)
                .expect("save Dovetail integer label on population");
        }
        harness.step();

        // Change `population` on disk from integers to formatted text values.
        // Without refreshing Dovetail labels on reload, the stale integer cast
        // would turn the text values into NULL and put the 3 rows into `world_cities__failed`.
        fs::write(
            &fixture.cities_csv,
            "city,country_code,population\n\
             Sydney,AU,5.3M\n\
             Melbourne,AU,5.1M\n\
             Tokyo,JP,14.0M\n",
        )
        .expect("rewrite population as text");

        click_protocol_reload_data(&mut harness);

        assert!(
            harness.state().notifications().iter().next().is_none(),
            "reload after retyping Dovetail column must succeed: {:?}",
            harness
                .state()
                .notifications()
                .iter()
                .map(|n| (&n.title, &n.body))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            duckdb_row_count(&dir, "world_cities__failed"),
            0,
            "retyped Dovetail column must not fail cast into __failed"
        );

        let db = arc::spec::protocol_db_path(&dir).expect("protocol db path");
        let conn = duckdb::Connection::open_with_flags(
            &db,
            duckdb::Config::default()
                .access_mode(duckdb::AccessMode::ReadOnly)
                .expect("read-only config"),
        )
        .expect("open protocol db");
        let non_null: i64 = conn
            .query_row(
                "SELECT count(population) FROM world_cities WHERE CAST(population AS VARCHAR) = '5.3M'",
                [],
                |row| row.get(0),
            )
            .expect("query reloaded population");
        assert_eq!(
            non_null, 1,
            "silver world_cities must hold the reloaded text value '5.3M' rather than NULL"
        );
    }
}
