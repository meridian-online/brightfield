//! Running a multi-table Protocol after adding a `Join tables on a key` step.
//!
//! Covers opening a two-CSV folder (`world_cities.csv` and `countries.csv`),
//! committing a `join-tables` step (`world_cities_joined_countries`), running
//! the Protocol, verifying upstream tables and the joined table are
//! materialised with zero Catalog Error in the grid or inspector, and clicking
//! the joined table node in the Spine (both from another table and after
//! reopening the Protocol from Home).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::support::harness::{button as button_at, collect_text, runner};
use brightfield_protocol::contract::Outcome;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{SpineRole, SpineRowDrawn};
use brightfield_shell::window::{Boot, MeridianApp, RightRailTab};
use brightfield_workbench::PaneKey;
use egui_kittest::kittest::Queryable;

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-multi-table-join-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "data"] {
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
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// Write a fresh two-CSV folder (`world_cities.csv` and `countries.csv`)
/// sharing `country_code`, returning the folder path.
fn write_two_csv_folder(slug: &str) -> PathBuf {
    let dir = scratch().join("data").join(slug);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a two-CSV folder");
    std::fs::write(
        dir.join("world_cities.csv"),
        concat!(
            "city,country_code,population\n",
            "Sydney,AU,5312000\n",
            "Melbourne,AU,5078000\n",
            "Auckland,NZ,1657000\n",
            "Wellington,NZ,215000\n",
            "Tokyo,JP,13960000\n",
            "Osaka,JP,2752000\n",
        ),
    )
    .expect("world_cities.csv");
    std::fs::write(
        dir.join("countries.csv"),
        concat!(
            "country_code,country_name,region\n",
            "AU,Australia,Oceania\n",
            "NZ,New Zealand,Oceania\n",
            "JP,Japan,Asia\n",
        ),
    )
    .expect("countries.csv");
    dir
}

fn key_event(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn db_table_rows(protocol_dir: &Path, table: &str) -> Option<i64> {
    let db = arc::spec::protocol_db_path(protocol_dir).ok()?;
    if !db.is_file() {
        return None;
    }
    let conn = duckdb::Connection::open_in_memory().ok()?;
    let escaped = db.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!(
        "ATTACH '{escaped}' AS __run (READ_ONLY); USE __run"
    ))
    .ok()?;
    conn.query_row(
        &format!("SELECT count(*) FROM \"{}\"", table.replace('"', "\"\"")),
        [],
        |row| row.get(0),
    )
    .ok()
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    last_text: Vec<String>,
    last_placed: Vec<(egui::Pos2, String)>,
}

impl Window {
    fn open_folder(dir: &Path) -> Self {
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
            last_placed: Vec::new(),
        };
        win.frame(Vec::new());
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        let pane = win
            .app
            .model_pane_mut()
            .expect("the two-CSV folder opens into the model pane");
        pane.finish_discovery();
        win.frame(Vec::new());
        if win.app.sources_browser().is_some() {
            win.frame(vec![key_event(egui::Key::Escape)]);
            win.frame(Vec::new());
        }
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1200.0),
            )),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        self.last_text = text.iter().map(|(_, s)| s.clone()).collect();
        self.last_placed = text;
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.frame(Vec::new());
        self.frame(Vec::new());
    }

    fn drawn_row(&self, label: &str) -> SpineRowDrawn {
        self.app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == label)
            .unwrap_or_else(|| {
                panic!(
                    "no drawn asset spine row {label:?} in {:?}",
                    self.app.spine_rows()
                )
            })
            .clone()
    }

    fn assert_no_catalog_error(&self, where_at: &str) {
        for line in &self.last_text {
            assert!(
                !line.contains("Catalog Error") && !line.contains("does not exist"),
                "{where_at}: unexpected DuckDB error drawn in window: {line:?}"
            );
        }
        for n in self.app.notifications().iter() {
            let body = n.body.as_deref().unwrap_or("");
            assert!(
                !body.contains("Catalog Error") && !body.contains("does not exist"),
                "{where_at}: unexpected notification {:?}: {body:?}",
                n.title
            );
        }
        assert_eq!(
            self.app.unheld_grid_said(),
            None,
            "{where_at}: grid fell back to unheld empty state"
        );
    }
}

/// Opens a two-CSV folder (`world_cities.csv` and `countries.csv`), adds and
/// keeps a `Join tables on a key` step (`world_cities_joined_countries`),
/// triggers `Run`, and asserts:
/// 1. Upstream tables (`world_cities` and `countries`) and the joined table
///    (`world_cities_joined_countries`) are materialised in DuckDB (both when
///    running incrementally and when running from a freshly cleared database).
/// 2. The joined table displays its rows in the grid immediately after `Run`
///    with zero `Catalog Error` or `No rows for ...` fallback.
/// 3. Clicking `world_cities_joined_countries` in the Spine opens its grid view
///    both while switching between tables and after reopening from Home.
#[test]
fn running_a_multi_table_protocol_after_adding_a_join_materialises_and_displays_the_joined_grid() {
    let data_dir = write_two_csv_folder("geo_integration");
    let mut win = Window::open_folder(&data_dir);
    let protocol_dir = win
        .app
        .model_pane()
        .expect("model pane open")
        .protocol
        .dir
        .clone();

    // Open `world_cities` in the grid from the model spine.
    let cities_row = win.drawn_row("world_cities");
    assert!(cities_row.control, "world_cities row must be clickable");
    win.click(cities_row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("world_cities"));
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());

    // Start the real `Join tables on a key` operation over `world_cities` on `country_code`.
    let join_spec = brightfield_shell::operation_ui::by_verb("join-tables")
        .expect("join-tables operation is registered");
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = Instant::now() + Duration::from_secs(120);
    let ctx = win.ctx.clone();
    while !win
        .app
        .start_operation_spec(&ctx, join_spec, from, Some("country_code"))
    {
        let said = win.app.operation_said().unwrap_or_default().to_string();
        assert!(said.starts_with("Reading arc's description"), "{said}");
        assert!(Instant::now() < deadline, "arc never described join-tables");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            Instant::now() < deadline,
            "spine pick columns never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    // Take `countries` from the spine pick and wait for the join draft preview.
    let under = win
        .app
        .spine_pick()
        .and_then(|p| p.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(under.as_deref(), Some("countries"));
    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    assert!(win.app.making().is_some(), "{:?}", win.app.operation_said());
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(120)),
        "join-tables draft reads did not finish"
    );
    win.frame(Vec::new());
    assert_eq!(
        win.app.draft_reads().and_then(|r| r.refusal()),
        None,
        "join-tables draft was refused"
    );

    // Commit (`Enter`) to keep `world_cities_joined_countries`.
    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    let kept: Vec<String> = win
        .app
        .chart_doc()
        .typed_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(kept, vec!["world_cities_joined_countries"]);

    // Wait for the kept step's preview and inspector column profile to settle.
    while win
        .app
        .chart_doc()
        .grid_preview()
        .is_none_or(|p| p.is_reading())
        || win.app.column_profile_under_way()
    {
        assert!(Instant::now() < deadline, "kept join preview never settled");
        std::thread::sleep(Duration::from_millis(10));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
    win.assert_no_catalog_error("before Run");
    assert!(
        win.app
            .column_facts_for("world_cities_joined_countries")
            .is_some(),
        "joined step column profile should be stored before Run"
    );

    // Trigger `Run` and verify the stored column profile remains available while the run is in
    // flight (not blanked to Reading), then wait for it to finish and land.
    assert!(win.app.run_protocol(&ctx), "Run did not start");
    if win.app.run_outstanding() {
        win.frame(Vec::new());
        if win.app.run_outstanding() {
            assert!(
                win.app
                    .column_facts_for("world_cities_joined_countries")
                    .is_some(),
                "stored column profile should stay available while Run is in flight"
            );
        }
    }
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "Protocol Run never landed");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    // Settle frames so `follow_the_canvas` moves onto the ran joined table and draws its grid.
    for _ in 0..4 {
        win.frame(Vec::new());
    }
    while win.app.column_profile_under_way() {
        assert!(Instant::now() < deadline, "post-run profile never settled");
        std::thread::sleep(Duration::from_millis(10));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    // 1. Upstream tables and joined table are materialised in the Protocol DB,
    //    and the latest run record succeeded with upstream steps ahead of the join.
    let record_path = brightfield_shell::run::record_paths_newest_first(&protocol_dir)
        .into_iter()
        .next()
        .expect("Run wrote a run record");
    let contract_text = std::fs::read_to_string(&record_path).expect("read run contract");
    let raw_contract: brightfield_protocol::Contract =
        serde_json::from_str(&contract_text).expect("parse run contract");
    assert_eq!(raw_contract.run.outcome, Outcome::Success);
    let step_names: Vec<&str> = raw_contract.steps.iter().map(|s| s.name.as_str()).collect();
    let join_pos = step_names
        .iter()
        .position(|&s| s == "world_cities_joined_countries")
        .expect("run record contains join step");
    for upstream in [
        "load_world_cities",
        "load_countries",
        "silver_world_cities",
        "silver_countries",
    ] {
        let pos = step_names
            .iter()
            .position(|&s| s == upstream)
            .unwrap_or_else(|| {
                panic!("run record missing upstream step {upstream}: {step_names:?}")
            });
        assert!(
            pos < join_pos,
            "upstream step {upstream} ({pos}) must precede join ({join_pos})"
        );
    }
    assert_eq!(db_table_rows(&protocol_dir, "world_cities"), Some(6));
    assert_eq!(db_table_rows(&protocol_dir, "countries"), Some(3));
    assert_eq!(
        db_table_rows(&protocol_dir, "world_cities_joined_countries"),
        Some(6)
    );

    // 2. Grid displays the joined table's rows immediately after Run with zero Catalog Error.
    win.assert_no_catalog_error("immediately after Run");
    assert!(
        !win.last_text
            .iter()
            .any(|t| t.contains("No rows for world_cities_joined_countries")),
        "grid wiped to No rows: {:?}",
        win.last_text
    );
    let grid = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("grid drew after Run");
    assert_eq!(grid.rows, 6, "joined grid must display all 6 joined rows");
    assert!(
        grid.columns >= 5,
        "joined grid should carry columns from both tables, got {}",
        grid.columns
    );
    let held_label = win
        .app
        .protocol_doc()
        .model
        .table()
        .and_then(|id| win.app.protocol_doc().model.label_of(id));
    assert_eq!(held_label, Some("world_cities_joined_countries"));

    // The Spine beside the grid marks `world_cities_joined_countries` as selected.
    let joined_row = win.drawn_row("world_cities_joined_countries");
    assert!(
        joined_row.washed,
        "joined table row should be selected on the spine after Run"
    );

    // Clicking another table (`countries`) and then clicking `world_cities_joined_countries`
    // in the Spine opens the joined table's grid view.
    let countries_row = win.drawn_row("countries");
    assert!(countries_row.control, "countries row should be clickable");
    win.click(countries_row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("countries"));
    assert_eq!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("countries grid")
            .rows,
        3
    );

    let joined_row = win.drawn_row("world_cities_joined_countries");
    assert!(
        joined_row.control,
        "joined table row should be clickable from another table's grid"
    );
    win.click(joined_row.rect.center());
    assert_eq!(
        win.app.model_grid_table(),
        Some("world_cities_joined_countries")
    );
    assert_eq!(
        win.app.chart_doc().grid_drawn().expect("joined grid").rows,
        6
    );
    win.assert_no_catalog_error("after clicking joined table from countries grid");

    // Switching back to `countries` and running must retain `world_cities_joined_countries` in
    // Open Places even though `land_run` invalidates the cached model spine before `sync_places`.
    let countries_row = win.drawn_row("countries");
    win.click(countries_row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("countries"));
    assert!(win.app.run_protocol(&ctx), "re-run from countries grid");
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "re-run never landed");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
    win.frame(Vec::new());
    let places = win
        .app
        .open_model_places()
        .map(|p| p.places().to_vec())
        .unwrap_or_default();
    assert!(
        places.contains(&brightfield_shell::spine::ModelPlace::Table(
            "world_cities_joined_countries".to_string()
        )),
        "joined table place must survive Run after spine invalidation: {places:?}"
    );

    // 3. Reopening the Protocol from Home lands on the Model pane with
    //    `world_cities_joined_countries` clickable in the Spine; clicking it opens its grid.
    let home_rect = win.app.home_rect().expect("Home button is drawn");
    win.click(home_rect.center());
    assert!(win.app.front_door_is_live(), "Home returned to front door");

    win.app
        .open_protocol_path(&ctx, &protocol_dir.to_string_lossy());
    win.frame(Vec::new());
    win.frame(Vec::new());
    assert!(
        win.app.model_pane().is_some() && !win.app.is_model_behind_grid(),
        "reopened multi-table Protocol opens on the model pane"
    );
    let reopened_joined = win.drawn_row("world_cities_joined_countries");
    assert!(
        reopened_joined.control,
        "reopened Protocol's joined table row must be clickable in the Spine"
    );
    win.click(reopened_joined.rect.center());
    assert!(
        win.app.is_model_behind_grid(),
        "clicking joined table in Spine must open its grid view"
    );
    assert_eq!(
        win.app.model_grid_table(),
        Some("world_cities_joined_countries")
    );
    assert_eq!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("reopened joined grid")
            .rows,
        6
    );
    win.assert_no_catalog_error("after reopening from Home and clicking joined table in Spine");

    // Also verify a fresh database (no pre-existing tables) materialises the upstream load and
    // silver steps before the join runs when `Run` is triggered.
    let db = arc::spec::protocol_db_path(&protocol_dir).expect("protocol db path");
    std::fs::remove_file(&db).expect("remove working db to verify fresh materialisation");
    assert_eq!(db_table_rows(&protocol_dir, "countries"), None);

    assert!(win.app.run_protocol(&ctx), "fresh-DB Run did not start");
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "fresh-DB Run never landed");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    for _ in 0..4 {
        win.frame(Vec::new());
    }
    assert_eq!(db_table_rows(&protocol_dir, "world_cities"), Some(6));
    assert_eq!(db_table_rows(&protocol_dir, "countries"), Some(3));
    assert_eq!(
        db_table_rows(&protocol_dir, "world_cities_joined_countries"),
        Some(6)
    );
    win.assert_no_catalog_error("after fresh-DB Run");
    assert_eq!(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("grid after fresh-DB Run")
            .rows,
        6
    );
}

/// `egui_kittest` end-to-end regression test covering the same two-CSV join,
/// `Run`, and Spine click flow through `egui_kittest::Harness` and AccessKit.
#[test]
fn kittest_clicking_joined_table_in_spine_after_run_and_reopen_opens_its_grid() {
    let data_dir = write_two_csv_folder("geo_kittest");
    let app = MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner()));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(1440.0, 1000.0))
        .with_pixels_per_point(1.0)
        .build_ui_state(
            |ui, app: &mut MeridianApp| {
                app.draw(ui);
            },
            app,
        );
    harness.step();

    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .open_path_knowing(&ctx, &data_dir.to_string_lossy(), &[]);
    harness
        .state_mut()
        .model_pane_mut()
        .expect("model pane open")
        .finish_discovery();
    let protocol_dir = harness
        .state()
        .model_pane()
        .expect("model pane open")
        .protocol
        .dir
        .clone();
    harness.step();
    if harness.state().sources_browser().is_some() {
        harness.key_press(egui::Key::Escape);
        harness.step();
    }

    let click_harness = |harness: &mut egui_kittest::Harness<'_, MeridianApp>, at: egui::Pos2| {
        harness.input_mut().events.extend([
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        harness.step();
        harness.step();
    };
    let asset_row_of = |harness: &egui_kittest::Harness<'_, MeridianApp>, label: &str| {
        harness
            .state()
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == label)
            .unwrap_or_else(|| {
                panic!(
                    "no drawn asset spine row {label:?} in {:?}",
                    harness.state().spine_rows()
                )
            })
            .clone()
    };

    // Click `world_cities` in the Spine via kittest pointer events.
    let cities_row = asset_row_of(&harness, "world_cities");
    assert!(cities_row.control, "world_cities control on spine");
    click_harness(&mut harness, cities_row.rect.center());
    assert_eq!(harness.state().model_grid_table(), Some("world_cities"));
    assert!(harness
        .state_mut()
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    harness.step();

    // Start `Join tables on a key` (`join-tables`) and commit `world_cities_joined_countries`.
    let join_spec = brightfield_shell::operation_ui::by_verb("join-tables")
        .expect("join-tables operation is registered");
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = Instant::now() + Duration::from_secs(120);
    while !harness
        .state_mut()
        .start_operation_spec(&ctx, join_spec, from, Some("country_code"))
    {
        let said = harness
            .state()
            .operation_said()
            .unwrap_or_default()
            .to_string();
        assert!(said.starts_with("Reading arc's description"), "{said}");
        assert!(Instant::now() < deadline, "arc never described join-tables");
        std::thread::sleep(Duration::from_millis(20));
        harness.step();
    }
    while harness
        .state()
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            Instant::now() < deadline,
            "spine pick columns never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.step();

    harness.key_press(egui::Key::Enter);
    harness.step();
    assert!(
        harness
            .state_mut()
            .finish_operation_reads(Duration::from_secs(120)),
        "join-tables draft reads did not finish"
    );
    harness.step();
    harness.key_press(egui::Key::Enter);
    harness.step();

    while harness
        .state()
        .chart_doc()
        .grid_preview()
        .is_none_or(|p| p.is_reading())
    {
        assert!(Instant::now() < deadline, "kept join preview never settled");
        std::thread::sleep(Duration::from_millis(10));
        harness.step();
    }

    // Trigger `Run` and settle.
    assert!(harness.state_mut().run_protocol(&ctx), "Run did not start");
    while harness.state().run_outstanding() {
        assert!(Instant::now() < deadline, "Run never landed");
        std::thread::sleep(Duration::from_millis(20));
        harness.step();
    }
    for _ in 0..4 {
        harness.step();
    }

    assert_eq!(db_table_rows(&protocol_dir, "world_cities"), Some(6));
    assert_eq!(db_table_rows(&protocol_dir, "countries"), Some(3));
    assert_eq!(
        db_table_rows(&protocol_dir, "world_cities_joined_countries"),
        Some(6)
    );
    assert_eq!(
        harness.state().unheld_grid_said(),
        None,
        "joined grid must not fall back to No rows"
    );
    assert_eq!(
        harness
            .state()
            .chart_doc()
            .grid_drawn()
            .expect("joined grid drawn after Run")
            .rows,
        6
    );
    assert!(
        harness.query_by_label_contains("Catalog Error").is_none(),
        "Inspector must show zero Catalog Error after Run"
    );
    assert!(
        harness
            .query_by_label_contains("No rows for world_cities_joined_countries")
            .is_none(),
        "Canvas must not display No rows for world_cities_joined_countries"
    );

    // Return Home, reopen the Protocol into the Model pane, and click the joined table node
    // in the Spine through `egui_kittest`.
    harness
        .query_by_label(brightfield_shell::window::HOME_CONTROL_NAME)
        .expect("Home control")
        .click();
    harness.step();
    harness.step();
    assert!(harness.state().front_door_is_live());

    harness
        .state_mut()
        .open_protocol_path(&ctx, &protocol_dir.to_string_lossy());
    harness.step();
    harness.step();
    assert!(harness.state().model_pane().is_some() && !harness.state().is_model_behind_grid());

    let joined_row = asset_row_of(&harness, "world_cities_joined_countries");
    assert!(
        joined_row.control,
        "joined table node must be a clickable control in the Spine"
    );
    click_harness(&mut harness, joined_row.rect.center());

    assert!(
        harness.state().is_model_behind_grid(),
        "clicking the joined table node in the Spine must open its grid view"
    );
    assert_eq!(
        harness.state().model_grid_table(),
        Some("world_cities_joined_countries")
    );
    assert_eq!(
        harness
            .state()
            .chart_doc()
            .grid_drawn()
            .expect("joined grid drawn after Spine click")
            .rows,
        6
    );
    assert_eq!(harness.state().unheld_grid_said(), None);
    assert!(
        harness.query_by_label_contains("Catalog Error").is_none(),
        "zero Catalog Error after clicking joined table in Spine"
    );
}

/// When refreshing a model table's grid copy fails (for example because the
/// Protocol database is missing), the rail's Columns tab over the kept step's
/// grid reports the failure rather than remaining on Reading indefinitely.
#[test]
fn copy_failure_surfaces_profile_error_instead_of_reading_forever() {
    let data_dir = write_two_csv_folder("geo_copy_fail");
    let mut win = Window::open_folder(&data_dir);
    let protocol_dir = win
        .app
        .model_pane()
        .expect("model pane open")
        .protocol
        .dir
        .clone();

    // Open `world_cities` in the grid, start `join-tables`, take `countries`,
    // wait for the draft preview, then delete the Protocol DB and `countries`
    // grid copy before keeping the step so the kept step's inspector profile
    // misses the cache and hits the copy-failure path.
    let cities_row = win.drawn_row("world_cities");
    win.click(cities_row.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("world_cities"));
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());

    let join_spec = brightfield_shell::operation_ui::by_verb("join-tables")
        .expect("join-tables operation is registered");
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = Instant::now() + Duration::from_secs(120);
    let ctx = win.ctx.clone();
    while !win
        .app
        .start_operation_spec(&ctx, join_spec, from, Some("country_code"))
    {
        assert!(Instant::now() < deadline, "arc never described join-tables");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            Instant::now() < deadline,
            "spine pick columns never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(120)),
        "join-tables draft reads did not finish"
    );
    win.frame(Vec::new());

    // Remove the Protocol DB and `countries` grid copy before committing the
    // kept step so refreshing `countries` fails when the inspector asks for
    // `world_cities_joined_countries`'s column profile.
    let db = arc::spec::protocol_db_path(&protocol_dir).expect("protocol db path");
    std::fs::remove_file(&db).expect("remove working db");
    let _ = std::fs::remove_file(protocol_dir.join(".grid").join("countries.parquet"));

    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    win.frame(Vec::new());

    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert!(
        !win.app
            .column_explorer_said()
            .is_some_and(|said| said.starts_with("Reading")),
        "copy failure must report Failed rather than staying on Reading: {:?}",
        win.app.column_explorer_said()
    );
    assert!(
        win.last_text
            .iter()
            .any(|t| t.contains("the Protocol has not been run")),
        "the Columns tab must surface the copy error; drew: {:?}",
        win.last_text
    );
}

/// **A stale model copy is written before the Columns tab's read starts**:
/// the grid's preview of a kept step writes it while the frame asks what the
/// grid shows, before the profile's key is worked out, so the one read the tab
/// starts reads the copy just written rather than starting over the copy-less
/// chain and again on the next frame once the copy is current.
#[test]
fn the_columns_tab_starts_one_read_over_a_rewritten_model_copy() {
    let data_dir = write_two_csv_folder("geo_copy_rewritten");
    let mut win = Window::open_folder(&data_dir);
    let protocol_dir = win
        .app
        .model_pane()
        .expect("model pane open")
        .protocol
        .dir
        .clone();
    let cities_row = win.drawn_row("world_cities");
    win.click(cities_row.rect.center());
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());

    let join_spec = brightfield_shell::operation_ui::by_verb("join-tables")
        .expect("join-tables operation is registered");
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = Instant::now() + Duration::from_secs(120);
    let ctx = win.ctx.clone();
    while !win
        .app
        .start_operation_spec(&ctx, join_spec, from, Some("country_code"))
    {
        assert!(Instant::now() < deadline, "arc never described join-tables");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            Instant::now() < deadline,
            "spine pick columns never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(120)),
        "join-tables draft reads did not finish"
    );
    win.frame(Vec::new());

    // The copy goes and the database stays, so the copy can be written again.
    let copy = protocol_dir.join(".grid").join("countries.parquet");
    std::fs::remove_file(&copy).expect("remove the countries copy");
    let started = win.app.column_profiles_started();

    win.frame(vec![key_event(egui::Key::Enter)]);
    while win.app.column_explorer_drawn().is_none() {
        assert!(
            Instant::now() < deadline,
            "the Columns tab never listed the kept step: {:?}",
            win.app.column_explorer_said()
        );
        std::thread::sleep(Duration::from_millis(10));
        win.frame(Vec::new());
    }
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    assert!(copy.is_file(), "the copy was written again");
    assert_eq!(
        win.app.column_profiles_started() - started,
        1,
        "one read over the rewritten copy"
    );
}

/// What `column`'s open numeric card in the Columns tab drew on the last
/// frame, if it is open.
fn explorer_numeric_card(
    win: &Window,
    column: &str,
) -> Option<brightfield_shell::column_explorer::NumericCardDrawn> {
    use brightfield_shell::column_explorer::CardParts;
    let drawn = win.app.column_explorer_drawn()?;
    drawn
        .cards
        .iter()
        .find(|card| card.column == column)
        .and_then(|card| match &card.parts {
            CardParts::Numeric(numeric) => Some(numeric.clone()),
            _ => None,
        })
}

/// **The Columns tab describes a joined grid after a run** as it does any
/// grid: the run moves the canvas to the joined table's grid and the tab to
/// Columns, the tab lists the columns the grid's header band describes, and
/// a card put on `log` reads the joined table's rows again, each of its six
/// positive populations, through the session the grid's rows are held in.
#[test]
fn the_columns_tab_describes_the_joined_grid_a_run_moves_to() {
    let data_dir = write_two_csv_folder("geo_columns_tab");
    let mut win = Window::open_folder(&data_dir);
    let cities_row = win.drawn_row("world_cities");
    win.click(cities_row.rect.center());
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());

    let join_spec = brightfield_shell::operation_ui::by_verb("join-tables")
        .expect("join-tables operation is registered");
    let from = brightfield_shell::operation_ui::Start::Spine { role: "other" };
    let deadline = Instant::now() + Duration::from_secs(120);
    let ctx = win.ctx.clone();
    while !win
        .app
        .start_operation_spec(&ctx, join_spec, from, Some("country_code"))
    {
        assert!(Instant::now() < deadline, "arc never described join-tables");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    while win
        .app
        .spine_pick()
        .is_some_and(|p| p.candidates().iter().any(|c| c.columns.is_none()))
    {
        assert!(
            Instant::now() < deadline,
            "spine pick columns never arrived"
        );
        std::thread::sleep(Duration::from_millis(5));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());
    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(120)),
        "join-tables draft reads did not finish"
    );
    win.frame(Vec::new());
    win.frame(vec![key_event(egui::Key::Enter)]);
    win.frame(Vec::new());

    assert!(win.app.run_protocol(&ctx), "Run did not start");
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "Protocol Run never landed");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    for _ in 0..4 {
        win.frame(Vec::new());
    }
    while win.app.column_profile_under_way()
        || win
            .app
            .column_explorer_said()
            .is_some_and(|said| said.starts_with("Reading"))
    {
        assert!(Instant::now() < deadline, "the Columns tab never settled");
        std::thread::sleep(Duration::from_millis(10));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    let held_label = win
        .app
        .protocol_doc()
        .model
        .table()
        .and_then(|id| win.app.protocol_doc().model.label_of(id));
    assert_eq!(
        held_label,
        Some("world_cities_joined_countries"),
        "fixture check: the run moved to the joined table"
    );
    assert!(
        win.app.is_model_behind_grid(),
        "fixture check: a grid holds the canvas"
    );
    assert_eq!(
        win.app.right_rail_tab(),
        RightRailTab::Columns,
        "the tab follow rule treats the joined grid as a grid"
    );

    // The tab lists the columns the header band describes, in its order.
    let header: Vec<String> = win
        .app
        .chart_doc()
        .header_drawn()
        .cells
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let drawn = win
        .app
        .column_explorer_drawn()
        .unwrap_or_else(|| panic!("the explorer drew: {:?}", win.app.column_explorer_said()));
    let listed: Vec<String> = drawn.rows.iter().map(|row| row.column.clone()).collect();
    assert_eq!(
        drawn.matched,
        win.app.chart_doc().column_facts().len(),
        "the tab lists every column the band describes: {listed:?}"
    );
    let grid_columns = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the joined grid drew")
        .columns;
    assert_eq!(
        drawn.matched, grid_columns,
        "the tab lists every column of the grid: {listed:?}"
    );
    assert!(!header.is_empty(), "fixture check: the header drew");
    let shared = header.len().min(listed.len());
    assert_eq!(listed[..shared], header[..shared]);

    // A card on `log` reads the joined table's rows, or says why it cannot.
    let at = drawn
        .rows
        .iter()
        .find(|row| row.column == "population")
        .expect("a population row")
        .name_rect
        .center();
    win.click(at);
    let card = explorer_numeric_card(&win, "population").expect("the population card opened");
    let log = card
        .switch
        .iter()
        .find(|(scale, _)| *scale == brightfield_shell::grid_scale::GridScale::Log)
        .expect("the switch offers log")
        .1
        .center();
    win.click(log);
    let card = loop {
        win.frame(Vec::new());
        let card = explorer_numeric_card(&win, "population").expect("the card stays open");
        if matches!(
            card.picture,
            brightfield_shell::column_explorer::Picture::Rebinned(_)
        ) || card
            .note
            .as_deref()
            .is_some_and(|n| n.starts_with("Could not"))
        {
            break card;
        }
        assert!(
            Instant::now() < deadline,
            "the log picture never landed: {:?}",
            card.note
        );
        std::thread::sleep(Duration::from_millis(5));
    };
    // A model table's grid is held in a session of the window's own, so the
    // card's rows are read again there: one read, over every joined row.
    assert_eq!(
        card.picture,
        brightfield_shell::column_explorer::Picture::Rebinned(brightfield_engine::RebinScale::Log),
        "{:?}",
        card.note
    );
    assert_eq!(
        win.app.explorer_rebins().started(),
        1,
        "one read was started"
    );
    let (rows, included) = win
        .app
        .explorer_rebins()
        .kept()
        .find(|(key, _)| key.column == "population")
        .map(|(key, answer)| (key.rows.clone(), answer.as_ref().map(|r| r.included).ok()))
        .expect("an answer is kept for the card");
    assert_eq!(rows.condition, None);
    // The file the card's rows are kept against is the one the run moved the
    // grid to: the joined table's rows, each with its country's name.
    let conn = duckdb::Connection::open_in_memory().expect("open DuckDB");
    let (joined, named): (i64, i64) = conn
        .query_row(
            &format!(
                "SELECT count(*), count(countries_country_name) FROM '{}'",
                rows.data.display()
            ),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap_or_else(|e| panic!("{:?} reads as the joined rows: {e}", rows.data));
    assert_eq!((joined, named), (6, 6), "{:?}", rows.data);
    assert_eq!(included, Some(6), "the bins cover the six joined rows");
}

/// In a Protocol of several sources a step's table opens from the Model view,
/// from its copy in the Protocol's `.grid` folder. A saved sort's grid shows
/// the sort's order there too: `city`, the first column, would sort these rows
/// with Auckland first.
#[test]
fn a_ran_sort_in_a_multi_table_protocol_shows_its_rows_in_order() {
    let data_dir = write_two_csv_folder("geo_sorted");
    let mut win = Window::open_folder(&data_dir);
    let cities = win.drawn_row("world_cities");
    win.click(cities.rect.center());
    assert_eq!(win.app.model_grid_table(), Some("world_cities"));
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: None,
            order: Some("population DESC".to_owned()),
        });
    win.frame(Vec::new());
    win.app
        .save_protocol(&win.ctx)
        .expect("the window has a Protocol to save")
        .expect("the Save records");
    win.frame(Vec::new());

    let deadline = Instant::now() + Duration::from_secs(120);
    assert!(win.app.run_protocol(&win.ctx), "the run did not start");
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        std::thread::sleep(Duration::from_millis(20));
        win.frame(Vec::new());
    }
    win.frame(Vec::new());

    const SORTED: &str = "world_cities_sorted_by_population";
    // The run left the window on the sorted table, moved to in place. Going
    // back to the model and opening the table from there reads its own copy.
    assert!(win.app.back_to_model(), "nothing unsaved holds the grid");
    win.frame(Vec::new());
    assert!(win.app.open_model_in_grid(
        &win.ctx,
        &brightfield_render::model_scene::Selection::Dataset(SORTED.to_owned()),
    ));
    win.frame(Vec::new());
    assert_eq!(win.app.model_grid_table(), Some(SORTED));
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.frame(Vec::new());
    assert!(
        win.app.chart_doc().grid_read_view().order.is_none(),
        "the order must come from the table, not from a pending `order by`"
    );

    let mut rows = win
        .app
        .chart_doc()
        .grid_drawn()
        .expect("the sorted table's grid drew")
        .row_cells
        .clone();
    rows.sort_by_key(|(row, ..)| *row);
    const CITIES: [&str; 6] = [
        "Tokyo",
        "Sydney",
        "Melbourne",
        "Osaka",
        "Auckland",
        "Wellington",
    ];
    let drawn: Vec<&str> = rows
        .iter()
        .filter_map(|(_, rect, clip)| {
            let seen = rect.intersect(*clip);
            win.last_placed
                .iter()
                .filter(|(at, _)| seen.contains(*at))
                .find_map(|(_, text)| CITIES.into_iter().find(|city| text == city))
        })
        .collect();
    assert_eq!(drawn, CITIES);
}
