//! End-to-end regression suite for inline pre-join key cleaning inside the Join
//! Profile workbench: Quick Normalise chips, 1-click fuzzy value mapping,
//! NULL-safe value exclusions, zero `__join_key_*` leakage with preserved
//! display case, single-file Protocol reopen restoration from
//! `-- brightfield-join:` headers, schema-preserving vs schema-breaking
//! in-place rewrites, and `Undo all` clean-step removal.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brightfield_engine::join_profile::JoinKind;
use brightfield_ossie::{KeyCleaning, KeyMapping, KeyNormalise};
use brightfield_render::model_scene::Selection;
use brightfield_shell::data_file;
use brightfield_shell::design::Mode;
use brightfield_shell::join_sql::{
    clean_step_sql, materialised_join_sql, BrightfieldCleanKeysHeader, BrightfieldJoinHeader,
    CleanSide,
};
use brightfield_shell::join_sync::{
    header_from_recorded_step, materialise_model_join, JoinCommitConfig,
};
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::harness::{button, key_down, runner};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root =
            std::env::temp_dir().join(format!("bf-inline-key-cleaning-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "work"] {
            std::fs::create_dir_all(root.join(sub)).expect("scratch folder");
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

fn fresh_dir(label: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = scratch().join("work").join(format!("{label}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    dir
}

/// Write a `world_cities.csv` + `countries.csv` folder containing:
/// - whitespace + case mismatch (`"  france  "` vs `"France"`)
/// - fuzzy name mismatch (`"United States"` vs `"United States of America"`)
/// - sentinel error string (`"No country found for alpha-2 code: XK"`)
/// - genuine SQL NULL country row (must be preserved by non-NULL exclusions!)
/// - matched `"Japan"` row
///
/// Wires `world_cities.country -> countries.name` in `model.ossie.yaml`.
fn write_dirty_world_cities_folder(dir: &Path) {
    let cities_csv = concat!(
        "city_id,city_name,country,population\n",
        "1,Paris,  france  ,2161000\n",
        "2,Tokyo,Japan,13960000\n",
        "3,New York,United States,8336000\n",
        "4,Pristina,No country found for alpha-2 code: XK,211000\n",
        "5,At Sea,,500\n",
    );
    let countries_csv = concat!(
        "iso2,name,region\n",
        "FR,France,Europe\n",
        "JP,Japan,Asia\n",
        "US,United States of America,Americas\n",
        "AQ,Antarctica,Antarctica\n",
    );
    std::fs::write(dir.join("world_cities.csv"), cities_csv).expect("write world_cities.csv");
    std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries.csv");
    let model_yaml = concat!(
        "version: 0.2.0.dev0\n",
        "name: dirty_world_cities\n",
        "datasets:\n",
        "- name: world_cities\n",
        "  source: world_cities.csv\n",
        "  primary_key:\n  - city_id\n",
        "  fields:\n",
        "  - name: city_id\n",
        "    expression:\n      sql: city_id\n",
        "  - name: city_name\n",
        "    expression:\n      sql: city_name\n",
        "  - name: country\n",
        "    expression:\n      sql: country\n",
        "  - name: population\n",
        "    expression:\n      sql: population\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"event\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"world_cities.csv\",\"rows\":5}'\n",
        "- name: countries\n",
        "  source: countries.csv\n",
        "  primary_key:\n  - iso2\n",
        "  fields:\n",
        "  - name: iso2\n",
        "    expression:\n      sql: iso2\n",
        "  - name: name\n",
        "    expression:\n      sql: name\n",
        "  - name: region\n",
        "    expression:\n      sql: region\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"reference\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"countries.csv\",\"rows\":4}'\n",
        "relationships:\n",
        "- name: world_cities_countries\n",
        "  from: world_cities\n",
        "  to: countries\n",
        "  from_columns:\n  - country\n",
        "  to_columns:\n  - name\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"grade\":\"likely\",\"evidence\":{\"value_overlap\":0.25,\"orphans\":4,\"child_rows\":5,\"child_type\":\"VARCHAR\",\"parent_type\":\"VARCHAR\",\"types_agree\":true,\"name_similarity\":0.25},\"cardinality\":\"N:1\",\"verified\":\"full\",\"decided_by\":\"analyst\",\"join_kind\":\"left\"}'\n",
    );
    std::fs::write(dir.join("model.ossie.yaml"), model_yaml).expect("write model.ossie.yaml");
}

fn open_protocol_db_ro(proto_dir: &Path) -> duckdb::Connection {
    let db = arc::spec::protocol_db_path(proto_dir).expect("protocol db path");
    let conn = duckdb::Connection::open_in_memory().expect("open memory duckdb");
    conn.execute_batch(&format!(
        "ATTACH '{}' AS __ro (READ_ONLY); USE __ro;",
        db.to_string_lossy().replace('\'', "''")
    ))
    .expect("attach protocol db read-only");
    conn
}

struct TestWin {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl TestWin {
    fn blank() -> Self {
        scratch();
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
        };
        win.frame(Vec::new());
        win
    }

    fn open_model_folder(dir: &Path) -> Self {
        let mut win = Self::blank();
        win.app
            .open_path_knowing(&win.ctx, &dir.to_string_lossy(), &[]);
        let pane = win
            .app
            .model_pane_mut()
            .expect("folder opens into model pane");
        pane.finish_discovery();
        let text = std::fs::read_to_string(dir.join("model.ossie.yaml")).expect("read model yaml");
        pane.save_model(brightfield_ossie::read(&text).expect("parse model"))
            .expect("initial model run succeeds");
        win.frame(Vec::new());
        if win.app.sources_browser().is_some() {
            win.key(egui::Key::Escape);
        }
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0 / 60.0;
        let raw = egui::RawInput {
            time: Some(self.time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 960.0),
            )),
            events,
            ..Default::default()
        };
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn key(&mut self, key: egui::Key) {
        self.frame(vec![key_down(key)]);
        self.frame(Vec::new());
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(vec![egui::Event::PointerMoved(at), button(at, true)]);
        self.frame(vec![button(at, false)]);
        self.frame(Vec::new());
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.to_string())]);
        self.frame(Vec::new());
    }

    fn verb(&mut self, name: &'static str) -> bool {
        self.app.open_queue().ask_verb(name);
        self.frame(Vec::new());
        let applied = self.app.verbs_applied().contains(&name);
        self.frame(Vec::new());
        applied
    }

    fn wait_until(
        &mut self,
        timeout: Duration,
        mut pred: impl FnMut(&MeridianApp) -> bool,
    ) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            self.frame(Vec::new());
            if pred(&self.app) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Drag the top edge of a bottom-docked workbench upward (or bottom edge of
    /// a top-docked workbench downward) so Column 1's Quick Normalise chips and
    /// Columns 2/3's unmatched key buttons sit cleanly inside the viewport.
    fn grow_workbench(&mut self, top_docked: bool) {
        let rect = self
            .app
            .join_workbench_drawn()
            .expect("workbench drew")
            .rect;
        let handle = if top_docked {
            egui::pos2(rect.center().x, rect.bottom() - 2.0)
        } else {
            egui::pos2(rect.center().x, rect.top() + 2.0)
        };
        let target = if top_docked {
            egui::pos2(handle.x, handle.y + 110.0)
        } else {
            egui::pos2(handle.x, handle.y - 110.0)
        };
        self.frame(vec![
            egui::Event::PointerMoved(handle),
            button(handle, true),
        ]);
        self.frame(vec![
            egui::Event::PointerMoved(target),
            button(target, false),
        ]);
        self.frame(Vec::new());
    }
}

/// The notice that a folder opened stays up over the window's bottom-right
/// corner for a few seconds. Even though toasts cap their width with wrapping
/// and let clicks pass through, keeping the notice short avoids visually
/// covering the workbench's left column, and Quick Normalise still takes
/// clicks while the notice is showing.
#[test]
fn quick_normalise_takes_a_click_while_the_opened_notice_is_up_for_a_long_folder_path() {
    let dir = fresh_dir("long-path")
        .join("p".repeat(100))
        .join("n".repeat(100));
    std::fs::create_dir_all(&dir).expect("create the long folder");
    write_dirty_world_cities_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    win.app.model_pane_mut().unwrap().focus.selected =
        Some(Selection::Relationship("world_cities_countries".into()));

    // Hold the window's clock while the profile is worked out, so the notice is
    // still up however long that takes.
    let opened = win.time;
    let deadline = Instant::now() + Duration::from_secs(60);
    while win
        .app
        .join_workbench_drawn()
        .and_then(|d| d.verification_badge.as_deref())
        .is_none()
    {
        assert!(Instant::now() < deadline, "Join Profile arrived");
        std::thread::sleep(Duration::from_millis(15));
        win.time = opened;
        win.frame(Vec::new());
    }
    win.grow_workbench(false);

    let chip = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .normalise_chips
        .iter()
        .find(|(label, _)| label == "Trim spaces")
        .map(|(_, rect)| *rect)
        .expect("Trim spaces drew");
    win.click(chip.center());
    assert!(
        !win.app.toasts().is_empty(),
        "the opened notice must still be up when the chip is clicked"
    );
    let bar = win
        .app
        .join_workbench_drawn()
        .and_then(|d| d.changes_bar_text.clone());
    assert!(
        bar.as_deref().is_some_and(|t| t.contains("Trim spaces")),
        "the click on Trim spaces must take: {bar:?}"
    );
}

#[test]
fn inline_key_cleaning_normalises_maps_excludes_null_safely_and_strips_helper_columns() {
    let dir = fresh_dir("clean-e2e");
    write_dirty_world_cities_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Select the relationship in Model view and wait for the Join Profile workbench.
    win.app.model_pane_mut().unwrap().focus.selected =
        Some(Selection::Relationship("world_cities_countries".into()));
    let ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .and_then(|d| d.verification_badge.as_deref())
            .is_some()
    });
    assert!(ready, "Join Profile arrived in Model view");
    win.grow_workbench(false);

    // 1. Toggle Quick Normalise chips: `Trim spaces` and `Ignore case`.
    for chip_name in ["Trim spaces", "Ignore case"] {
        let chip_rect = win
            .app
            .join_workbench_drawn()
            .expect("workbench drew")
            .normalise_chips
            .iter()
            .find(|(label, _)| label.contains(chip_name))
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("expected normalise chip {chip_name}"));
        assert!(
            chip_rect.height() > 8.0,
            "chip {chip_name} must be in view, not clipped to {chip_rect:?}"
        );
        assert_eq!(
            win.ctx.layer_id_at(chip_rect.center()),
            Some(egui::LayerId::background()),
            "nothing may cover chip {chip_name}"
        );
        win.click(chip_rect.center());
        // The verification badge is already up from the previous figures, so
        // wait for the Changes bar to name the option that was just set.
        let settled = win.wait_until(Duration::from_secs(60), |app| {
            app.join_workbench_drawn()
                .and_then(|d| d.changes_bar_text.as_deref())
                .is_some_and(|t| t.contains(chip_name))
        });
        assert!(settled, "the Changes bar names {chip_name} after its click");
    }

    // 2. `United States of America` does not begin `United States`, so it is no
    //    one-click offer. Open Choose on that row and pick it there.
    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    assert!(
        !drawn
            .map_buttons
            .iter()
            .any(|(from, _, _)| from == "United States"),
        "a near spelling must stay behind Choose: {:?}",
        drawn.map_buttons
    );
    let choose_rect = drawn
        .edit_buttons
        .iter()
        .find(|(side, val, _)| *side == CleanSide::Left && val == "United States")
        .map(|(_, _, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "expected Choose on United States, got {:?}",
                drawn.edit_buttons
            )
        });
    win.click(choose_rect.center());
    let drawn = win.app.join_workbench_drawn().expect("workbench drew");
    let suggestion_rect = drawn
        .popover_suggestions
        .iter()
        .find(|(target, _)| target == "United States of America")
        .map(|(_, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "expected United States of America behind Choose, got {:?}",
                drawn.popover_suggestions
            )
        });
    win.click(suggestion_rect.center());
    let mapped_settled = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .is_some_and(|d| !d.left_unmatched_keys.iter().any(|k| k == "United States"))
    });
    assert!(
        mapped_settled,
        "United States matched after choosing its target"
    );

    // 3. Open inline edit popover for `No country found for alpha-2 code: XK`
    //    and click `Exclude rows with this value` (NULL exclusion stays OFF).
    let xk_val = "No country found for alpha-2 code: XK";
    let edit_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .edit_buttons
        .iter()
        .find(|(side, val, _)| *side == CleanSide::Left && val == xk_val)
        .map(|(_, _, r)| *r)
        .unwrap_or_else(|| {
            panic!(
                "expected edit button for {xk_val}, got {:?}",
                win.app.join_workbench_drawn().unwrap().edit_buttons
            )
        });
    win.click(edit_rect.center());
    let exclude_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .popover_exclude_button
        .expect("popover Exclude rows button drew");
    win.click(exclude_rect.center());
    let excluded_settled = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .is_some_and(|d| !d.left_unmatched_keys.iter().any(|k| k == xk_val))
    });
    assert!(excluded_settled, "XK sentinel excluded cleanly");
    assert!(
        win.app
            .join_workbench_drawn()
            .and_then(|d| d.changes_bar_text.clone())
            .is_some_and(|t| t.contains("Pre-join key fixes")),
        "Pre-join key fixes Changes bar must render"
    );

    // 4. Materialise to record `world_cities_clean_keys`, `countries_clean_keys`,
    //    and `world_cities_joined_countries`.
    let mat_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .action_buttons
        .iter()
        .find(|(label, _)| label == "Materialise as Protocol step ->")
        .map(|(_, r)| *r)
        .expect("Materialise as Protocol step -> button drew");
    win.click(mat_rect.center());
    win.frame(Vec::new());

    let manifest = arc::spec::Manifest::load(&proto_dir).expect("load manifest");
    let step_names: Vec<&str> = manifest
        .top_level_steps()
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    for expected in [
        "world_cities_clean_keys",
        "countries_clean_keys",
        "world_cities_joined_countries",
    ] {
        assert!(
            step_names.contains(&expected),
            "expected recorded step {expected} in manifest: {step_names:?}"
        );
    }
    for clean_name in ["world_cities_clean_keys", "countries_clean_keys"] {
        let step = manifest
            .top_level_steps()
            .iter()
            .find(|s| s.name == clean_name)
            .expect("clean step present");
        assert_eq!(step.stage.as_deref(), Some("join"), "{clean_name}");
        assert_eq!(
            step.group.as_deref(),
            Some("join/world_cities_joined_countries"),
            "{clean_name}"
        );
        assert_eq!(
            step.tags,
            vec!["plumbing".to_string(), "pre-join".to_string()],
            "{clean_name}"
        );
    }
    let join_step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name == "world_cities_joined_countries")
        .expect("join step present");
    assert_eq!(join_step.stage.as_deref(), Some("join"));
    assert_eq!(join_step.group, None);
    assert!(join_step.tags.is_empty());

    // 5. Inspect DuckDB output:
    //    - ZERO `__join_key_*` columns
    //    - Clean display case preserved (`United States of America`) with matched region
    //    - Paris matched `France` (`Europe`) after Trim + Ignore case
    //    - XK sentinel excluded
    //    - NULL-country row (`At Sea`) PRESERVED (NULL-safe exclusion!)
    let conn = open_protocol_db_ro(&proto_dir);
    let mut stmt = conn
        .prepare("DESCRIBE world_cities_joined_countries")
        .expect("describe output");
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .expect("query columns")
        .map(|r| r.expect("col name"))
        .collect();
    assert!(
        cols.iter().all(|c| !c.starts_with("__join_key_")),
        "DuckDB output must hold zero __join_key_* columns, got {cols:?}"
    );

    let mut rows_stmt = conn
        .prepare(
            "SELECT city_name, country, countries_region FROM world_cities_joined_countries ORDER BY city_id",
        )
        .expect("query output rows");
    let rows: Vec<(String, Option<String>, Option<String>)> = rows_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .expect("map rows")
        .map(|r| r.expect("row"))
        .collect();
    assert_eq!(rows.len(), 4, "XK row excluded, 4 rows remain: {rows:?}");
    assert_eq!(
        rows[0],
        (
            "Paris".into(),
            Some("  france  ".into()),
            Some("Europe".into())
        ),
        "Trim + Ignore case matched Paris -> Europe without mutating display value"
    );
    assert_eq!(
        rows[1],
        ("Tokyo".into(), Some("Japan".into()), Some("Asia".into()))
    );
    assert_eq!(
        rows[2],
        (
            "New York".into(),
            Some("United States of America".into()),
            Some("Americas".into())
        ),
        "1-click mapping preserved clean display case 'United States of America' and matched Americas"
    );
    assert_eq!(
        rows[3],
        ("At Sea".into(), None, None),
        "NULL-country row must be preserved by non-NULL exclusion"
    );
}

#[test]
fn single_file_protocol_reopen_restores_join_profile_and_key_cleaning() {
    let dir = scratch().join("protocols").join("single-file-reopen");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create single-file protocol dir");
    std::fs::write(
        dir.join("world_cities.csv"),
        concat!(
            "city_id,city_name,country\n",
            "1,Paris,  france  \n",
            "2,New York,United States\n",
            "3,Tokyo,Japan\n",
        ),
    )
    .expect("write world_cities.csv");
    std::fs::write(
        dir.join("countries.csv"),
        concat!(
            "iso2,name,region\n",
            "FR,France,Europe\n",
            "US,United States of America,Americas\n",
            "JP,Japan,Asia\n",
        ),
    )
    .expect("write countries.csv");

    // Save a single-file Protocol (NO model.ossie.yaml!) with a second read-file
    // step and a cleaned join recorded with `-- brightfield-join:` header.
    let opened = data_file::open(&dir.join("world_cities.csv").to_string_lossy()).expect("open");
    opened
        .protocol
        .save_to(&dir)
        .expect("save single-file protocol");
    assert!(
        !dir.join("model.ossie.yaml").exists(),
        "single-file Protocol must not have model.ossie.yaml"
    );
    let read_countries = StepRequest {
        long_name: "read-file".into(),
        on: None,
        reads: Vec::new(),
        args: vec![("path".into(), "./countries.csv".into())],
    };
    operation::record_step(&runner(), &dir, "countries", &read_countries)
        .expect("record countries read-file");

    let cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            strip_accents: false,
            ignore_whitespace: false,
        },
        left_mappings: vec![KeyMapping {
            column: "country".into(),
            from: "United States".into(),
            to: "United States of America".into(),
        }],
        ..Default::default()
    };
    let left_clean_hdr = BrightfieldCleanKeysHeader {
        source_table: "world_cities".into(),
        side: CleanSide::Left,
        key_columns: vec!["country".into()],
        normalise: cleaning.normalise,
        mappings: cleaning.left_mappings.clone(),
        exclude_values: Default::default(),
        exclude_nulls: false,
    };
    let right_clean_hdr = BrightfieldCleanKeysHeader {
        source_table: "countries".into(),
        side: CleanSide::Right,
        key_columns: vec!["name".into()],
        normalise: cleaning.normalise,
        mappings: Vec::new(),
        exclude_values: Default::default(),
        exclude_nulls: false,
    };
    let left_sql = clean_step_sql("world_cities_clean_keys", &left_clean_hdr);
    let right_sql = clean_step_sql("countries_clean_keys", &right_clean_hdr);
    operation::record_sql(&runner(), &dir, &left_sql, "world_cities_clean_keys")
        .expect("record left clean step");
    operation::record_sql(&runner(), &dir, &right_sql, "countries_clean_keys")
        .expect("record right clean step");

    let join_hdr = BrightfieldJoinHeader {
        left_table: "world_cities".into(),
        right_table: "countries".into(),
        kind: "left".into(),
        left_columns: vec!["country".into()],
        right_columns: vec!["name".into()],
        using_layout: false,
        condition: None,
        prefix: None,
        left_clean_step: Some("world_cities_clean_keys".into()),
        right_clean_step: Some("countries_clean_keys".into()),
        key_cleaning: Some(cleaning),
    };
    let join_sql = materialised_join_sql("world_cities_joined_countries", &join_hdr, &[false]);
    operation::record_sql(&runner(), &dir, &join_sql, "world_cities_joined_countries")
        .expect("record cleaned join step");
    brightfield_shell::own_files::run_preview(&dir, &runner()).expect("run single-file protocol");

    // Reopen the single-file Protocol via its manifest (`arcform.yaml`, no
    // `model.ossie.yaml` present) in a fresh window and verify the Join
    // Profile workbench + key cleaning restore purely from `-- brightfield-join:`.
    let manifest_path = dir.join("arcform.yaml");
    let mut reopened = TestWin::blank();
    reopened
        .app
        .open_path_knowing(&reopened.ctx, &manifest_path.to_string_lossy(), &[]);
    let loaded = reopened.wait_until(Duration::from_secs(60), |app| {
        !app.front_door_is_live() && app.model_pane().is_none()
    });
    assert!(loaded, "reopened single-file Protocol loaded");
    // Click the `world_cities_joined_countries` Asset row directly on the Spine
    // (interactive spine opens a table's grid on Asset click without a separate `grid` View row).
    let rows = reopened.app.spine_rows().to_vec();
    let asset_row = rows
        .iter()
        .find(|r| {
            r.role == brightfield_shell::protocol::SpineRole::Asset
                && r.label == "world_cities_joined_countries"
        })
        .unwrap_or_else(|| {
            let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
            panic!(
                "expected Asset row world_cities_joined_countries on Spine, got {labels:?}; holds={:?}",
                reopened.app.canvas_holds(),
            )
        });
    reopened.click(asset_row.rect.center());
    reopened.frame(Vec::new());

    // Clean 100%-matched join starts collapsed on its 1-line strip; expand it
    // and assert the restored cleaning fixes and 100% match profile.
    let strip_ready = reopened.wait_until(Duration::from_secs(30), |app| {
        app.join_strip_text()
            .is_some_and(|t| t.contains("100%") && t.contains("matched"))
    });
    assert!(
        strip_ready,
        "single-file Protocol reopen should restore Join Profile strip: drawn={:?}, restricted={}, table={:?}, holds={:?}",
        reopened.app.join_workbench_drawn(),
        reopened.app.restricted().is_some(),
        reopened.app.protocol_model().table_label(),
        reopened.app.canvas_holds(),
    );
    let expand_rect = reopened
        .app
        .join_workbench_drawn()
        .expect("strip drew")
        .action_buttons
        .iter()
        .find(|(label, _)| label == "Expand Join Profile")
        .map(|(_, r)| *r)
        .expect("Expand Join Profile button");
    reopened.click(expand_rect.center());
    reopened.frame(Vec::new());
    let wb = reopened
        .app
        .join_workbench_drawn()
        .expect("expanded workbench drew on reopened single-file Protocol");
    assert!(
        wb.changes_bar_text
            .as_deref()
            .is_some_and(|t| t.contains("Pre-join key fixes (3)")),
        "reopened single-file Protocol must restore all 3 key cleaning fixes (Trim, Ignore case, Map), got {:?}",
        wb.changes_bar_text
    );
}

#[test]
fn committed_join_in_place_rewrite_schema_guard_and_undo_all() {
    let dir = fresh_dir("rewrite-guard-undo");
    write_dirty_world_cities_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Materialise the join with Trim + Ignore case + United States mapping so
    // both `world_cities_clean_keys` and `countries_clean_keys` exist on disk.
    let model = win.app.model_pane().unwrap().model.clone();
    let mut cfg = JoinCommitConfig::from_relationship(&model.relationships[0]);
    cfg.key_cleaning = KeyCleaning {
        normalise: KeyNormalise {
            trim_spaces: true,
            ignore_case: true,
            strip_accents: false,
            ignore_whitespace: false,
        },
        left_mappings: vec![KeyMapping {
            column: "country".into(),
            from: "United States".into(),
            to: "United States of America".into(),
        }],
        ..Default::default()
    };
    let (updated_model, res) = materialise_model_join(
        &runner(),
        &proto_dir,
        &model,
        "world_cities_countries",
        &cfg,
    )
    .expect("materialise cleaned join");
    win.app
        .model_pane_mut()
        .unwrap()
        .adopt_model_update(updated_model)
        .expect("adopt updated model");
    let step_name = res.step_name;
    let left_clean = res.left_clean_step.expect("left clean step recorded");
    let right_clean = res.right_clean_step.expect("right clean step recorded");

    // Open the materialised join step in Grid view and expand the workbench.
    assert!(win
        .app
        .open_model_in_grid(&win.ctx.clone(), &Selection::Dataset(step_name.clone())));
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
    let ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn().is_some()
            && (app.join_strip_text().is_some()
                || app
                    .join_workbench_drawn()
                    .and_then(|d| d.verification_badge.as_deref())
                    .is_some())
    });
    assert!(ready, "committed join workbench ready");
    if let Some(expand_rect) = win.app.join_workbench_drawn().and_then(|d| {
        d.action_buttons
            .iter()
            .find(|(l, _)| l == "Expand Join Profile")
            .map(|(_, r)| *r)
    }) {
        win.click(expand_rect.center());
        win.frame(Vec::new());
    }

    // 1. Schema-preserving in-place rewrite (`left -> inner`): rewrites
    //    immediately without confirmation bar.
    let inner_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .venn_kinds
        .iter()
        .find(|(k, _)| *k == JoinKind::Inner)
        .map(|(_, r)| *r)
        .expect("Inner Venn button drew");
    win.click(inner_rect.center());
    win.frame(Vec::new());
    let apply_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .action_buttons
        .iter()
        .find(|(l, _)| l == "Apply changes")
        .map(|(_, r)| *r)
        .expect("Apply changes button drew after switching to Inner");
    win.click(apply_rect.center());
    win.frame(Vec::new());

    let hdr_after_inner =
        header_from_recorded_step(&proto_dir, &step_name).expect("header after inner rewrite");
    assert_eq!(
        hdr_after_inner.kind, "inner",
        "schema-preserving left -> inner rewrite applied immediately in place"
    );
    assert!(
        win.app
            .join_workbench_drawn()
            .and_then(|d| d.schema_warning_bar.clone())
            .is_none(),
        "schema-preserving rewrite must not trigger confirmation bar"
    );

    // 2. Record a downstream step reading `countries_region`, then change
    //    `prefix` -> triggers schema-breaking confirmation bar without mutating SQL.
    let downstream_sql = format!(
        "CREATE OR REPLACE TABLE regional_pop AS\nSELECT countries_region, SUM(population) AS total_pop FROM \"{step_name}\" GROUP BY countries_region;\n"
    );
    operation::record_sql(&runner(), &proto_dir, &downstream_sql, "regional_pop")
        .expect("record downstream regional_pop step");
    let manifest_before = arc::spec::Manifest::load(&proto_dir).expect("manifest");
    let join_sql_path = proto_dir.join(
        manifest_before
            .top_level_steps()
            .iter()
            .find(|s| s.name == step_name)
            .and_then(|s| s.sql.as_deref())
            .expect("join sql path"),
    );
    let sql_before_prefix = std::fs::read_to_string(&join_sql_path).expect("read join sql");

    // Expand if collapsed after reload, then edit prefix field to `ctry_`.
    if let Some(expand_rect) = win.app.join_workbench_drawn().and_then(|d| {
        d.action_buttons
            .iter()
            .find(|(l, _)| l == "Expand Join Profile")
            .map(|(_, r)| *r)
    }) {
        win.click(expand_rect.center());
        win.frame(Vec::new());
    }
    let prefix_rect = win
        .ctx
        .read_response(egui::Id::new(
            brightfield_shell::operation_ui::join_tables::PREFIX_FIELD,
        ))
        .expect("prefix TextEdit drew")
        .rect;
    win.click(prefix_rect.center());
    win.type_text("ctry_");
    let apply_prefix_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .action_buttons
        .iter()
        .find(|(l, _)| l == "Apply changes")
        .map(|(_, r)| *r)
        .expect("Apply changes button drew after prefix edit");
    win.click(apply_prefix_rect.center());
    win.frame(Vec::new());

    let warning = win
        .app
        .join_workbench_drawn()
        .and_then(|d| d.schema_warning_bar.clone())
        .expect("schema-breaking prefix change must surface inline confirmation warning");
    assert!(
        warning.contains("regional_pop"),
        "schema warning must name downstream step regional_pop: {warning}"
    );
    assert_eq!(
        std::fs::read_to_string(&join_sql_path).expect("read join sql"),
        sql_before_prefix,
        "schema-breaking prefix edit must not overwrite SQL before confirmation"
    );

    // Cancel the prefix edit by resetting prefix back to empty, remove the
    // downstream step, then click `Undo all` + `Apply changes` and verify both
    // unshared clean steps AND their SQL files are deleted!
    let _ = operation::remove_step(&runner(), &proto_dir, "regional_pop");
    // Reopen the committed join step cleanly so prefix is reset to default.
    assert!(win.app.back_to_model());
    win.frame(Vec::new());
    assert!(win
        .app
        .open_model_in_grid(&win.ctx.clone(), &Selection::Dataset(step_name.clone())));
    let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
    let ready2 = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn().is_some()
    });
    assert!(ready2);
    if let Some(expand_rect) = win.app.join_workbench_drawn().and_then(|d| {
        d.action_buttons
            .iter()
            .find(|(l, _)| l == "Expand Join Profile")
            .map(|(_, r)| *r)
    }) {
        win.click(expand_rect.center());
        win.frame(Vec::new());
    }

    // Record clean-step SQL file paths before Undo all.
    let manifest_clean = arc::spec::Manifest::load(&proto_dir).expect("manifest with clean steps");
    let left_clean_sql = proto_dir.join(
        manifest_clean
            .top_level_steps()
            .iter()
            .find(|s| s.name == left_clean)
            .and_then(|s| s.sql.as_deref())
            .expect("left clean sql path"),
    );
    let right_clean_sql = proto_dir.join(
        manifest_clean
            .top_level_steps()
            .iter()
            .find(|s| s.name == right_clean)
            .and_then(|s| s.sql.as_deref())
            .expect("right clean sql path"),
    );
    assert!(left_clean_sql.exists() && right_clean_sql.exists());

    let undo_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .action_buttons
        .iter()
        .find(|(l, _)| l == "Undo all")
        .map(|(_, r)| *r)
        .expect("Undo all button drew on Changes bar");
    win.click(undo_rect.center());
    win.frame(Vec::new());
    let apply_undo_rect = win
        .app
        .join_workbench_drawn()
        .expect("workbench drew")
        .action_buttons
        .iter()
        .find(|(l, _)| l == "Apply changes")
        .map(|(_, r)| *r)
        .expect("Apply changes button drew after Undo all");
    win.click(apply_undo_rect.center());
    win.frame(Vec::new());

    let manifest_after_undo = arc::spec::Manifest::load(&proto_dir).expect("manifest after undo");
    assert!(
        !manifest_after_undo
            .top_level_steps()
            .iter()
            .any(|s| s.name == left_clean),
        "Undo all must remove unshared {left_clean} from arcform.yaml"
    );
    assert!(
        !manifest_after_undo
            .top_level_steps()
            .iter()
            .any(|s| s.name == right_clean),
        "Undo all must remove unshared {right_clean} from arcform.yaml"
    );
    assert!(
        !left_clean_sql.exists(),
        "Undo all must delete {}",
        left_clean_sql.display()
    );
    assert!(
        !right_clean_sql.exists(),
        "Undo all must delete {}",
        right_clean_sql.display()
    );
}
