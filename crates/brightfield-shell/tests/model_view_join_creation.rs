//! End-to-end regression suite for direct Model-view join creation, card column
//! previews, `+ Add join` across Diagram/List/Organise (including 0-join
//! models), live Join Profile diagnostics, first-class materialised Spine steps
//! with downstream filtering and charting, and bidirectional Grid `&` sync into
//! `model.ossie.yaml`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use brightfield_keys::ribbon::Stage;
use brightfield_render::model_scene::{card_port_point, PortSide, Selection};
use brightfield_shell::design::Mode;
use brightfield_shell::model_pane::ModelView;
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::ribbon::RibbonPick;
use brightfield_shell::window::{Boot, MeridianApp};

use crate::support::harness::{button, key_down, press, runner};

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!(
            "bf-model-view-join-creation-{}",
            std::process::id()
        ));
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

/// Write a representative `world_cities.csv` + `countries.csv` folder with
/// dirty country names, matched countries, right-only countries, and zero
/// initial joins in `model.ossie.yaml`.
fn write_world_cities_countries_folder(dir: &Path) {
    let cities_csv = concat!(
        "city_id,city_name,country,population,lat,lng\n",
        "1,Paris,France,2161000,48.8566,2.3522\n",
        "2,Tokyo,Japan,13960000,35.6762,139.6503\n",
        "3,New York,United States,8336000,40.7128,-74.0060\n",
        "4,London,United Kingdom,8982000,51.5072,-0.1276\n",
        "5,Amsterdam,Netherlands,872000,52.3676,4.9041\n",
        "6,Pristina,No country found for alpha-2 code: XK,211000,42.6629,21.1655\n",
    );
    let countries_csv = concat!(
        "iso2,name,region,subregion,area_km2\n",
        "FR,France,Europe,Western Europe,551695\n",
        "JP,Japan,Asia,Eastern Asia,377975\n",
        "US,United States of America,Americas,Northern America,9833520\n",
        "GB,United Kingdom of Great Britain and Northern Ireland,Europe,Northern Europe,243610\n",
        "NL,Netherlands (Kingdom of the),Europe,Western Europe,41850\n",
        "AQ,Antarctica,Antarctica,Antarctica,14200000\n",
    );
    std::fs::write(dir.join("world_cities.csv"), cities_csv).expect("write world_cities.csv");
    std::fs::write(dir.join("countries.csv"), countries_csv).expect("write countries.csv");
    let model_yaml = concat!(
        "version: 0.2.0.dev0\n",
        "name: world_cities_countries\n",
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
        "    custom_extensions:\n",
        "    - vendor_name: MERIDIAN\n",
        "      data: '{\"finetype\":\"geography.location.country\",\"decided_by\":\"analyst\"}'\n",
        "  - name: population\n",
        "    expression:\n      sql: population\n",
        "  - name: lat\n",
        "    expression:\n      sql: lat\n",
        "  - name: lng\n",
        "    expression:\n      sql: lng\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"event\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"world_cities.csv\",\"rows\":6}'\n",
        "- name: countries\n",
        "  source: countries.csv\n",
        "  primary_key:\n  - iso2\n",
        "  fields:\n",
        "  - name: iso2\n",
        "    expression:\n      sql: iso2\n",
        "  - name: name\n",
        "    expression:\n      sql: name\n",
        "    custom_extensions:\n",
        "    - vendor_name: MERIDIAN\n",
        "      data: '{\"finetype\":\"geography.location.country\",\"decided_by\":\"analyst\"}'\n",
        "  - name: region\n",
        "    expression:\n      sql: region\n",
        "  - name: subregion\n",
        "    expression:\n      sql: subregion\n",
        "  - name: area_km2\n",
        "    expression:\n      sql: area_km2\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"reference\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"countries.csv\",\"rows\":6}'\n",
        "relationships: []\n",
    );
    std::fs::write(dir.join("model.ossie.yaml"), model_yaml).expect("write model.ossie.yaml");
}

/// Write a `flights.csv` + `airports.csv` multi-table folder with zero initial
/// joins so Grid `&` sync can be verified on distinct key pairs (`origin`,
/// `dest`) and derived steps.
fn write_flights_airports_folder(dir: &Path) {
    let flights_csv = concat!(
        "flight_id,origin,dest,distance\n",
        "1,SYD,MEL,713\n",
        "2,MEL,BNE,1374\n",
        "3,BNE,SYD,732\n",
        "4,SYD,PER,3290\n",
    );
    let airports_csv = concat!(
        "code,airport_name\n",
        "SYD,Sydney Kingsford Smith\n",
        "MEL,Melbourne Tullamarine\n",
        "BNE,Brisbane\n",
        "PER,Perth\n",
    );
    std::fs::write(dir.join("flights.csv"), flights_csv).expect("write flights.csv");
    std::fs::write(dir.join("airports.csv"), airports_csv).expect("write airports.csv");
    let model_yaml = concat!(
        "version: 0.2.0.dev0\n",
        "name: flights_airports\n",
        "datasets:\n",
        "- name: flights\n",
        "  source: flights.csv\n",
        "  primary_key:\n  - flight_id\n",
        "  fields:\n",
        "  - name: flight_id\n",
        "    expression:\n      sql: flight_id\n",
        "  - name: origin\n",
        "    expression:\n      sql: origin\n",
        "  - name: dest\n",
        "    expression:\n      sql: dest\n",
        "  - name: distance\n",
        "    expression:\n      sql: distance\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"event\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"flights.csv\",\"rows\":4}'\n",
        "- name: airports\n",
        "  source: airports.csv\n",
        "  primary_key:\n  - code\n",
        "  fields:\n",
        "  - name: code\n",
        "    expression:\n      sql: code\n",
        "  - name: airport_name\n",
        "    expression:\n      sql: airport_name\n",
        "  custom_extensions:\n",
        "  - vendor_name: MERIDIAN\n",
        "    data: '{\"role\":\"reference\",\"role_evidence\":[],\"excluded\":false,\"decided_by\":\"analyst\",\"source_file\":\"airports.csv\",\"rows\":4}'\n",
        "relationships: []\n",
    );
    std::fs::write(dir.join("model.ossie.yaml"), model_yaml).expect("write model.ossie.yaml");
}

fn collect_text_rects(shape: &egui::epaint::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::epaint::Shape::Text(text) => {
            out.push((text.galley.text().to_string(), text.visual_bounding_rect()));
        }
        egui::epaint::Shape::Vec(shapes) => {
            for s in shapes {
                collect_text_rects(s, out);
            }
        }
        _ => {}
    }
}

struct TestWin {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    text_rects: Vec<(String, egui::Rect)>,
}

impl TestWin {
    fn open_model_folder(dir: &Path) -> Self {
        scratch();
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light).running_with(Some(runner())),
            ctx: egui::Context::default(),
            time: 0.0,
            text_rects: Vec::new(),
        };
        win.frame(Vec::new());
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
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.text_rects.clear();
        for clipped in &out.shapes {
            collect_text_rects(&clipped.shape, &mut self.text_rects);
        }
    }

    fn click_text(&mut self, needle: &str) {
        let pos = self
            .text_rects
            .iter()
            .rev()
            .find(|(s, _)| s.contains(needle))
            .unwrap_or_else(|| {
                let sample: Vec<&str> = self.text_rects.iter().map(|(s, _)| s.as_str()).collect();
                panic!("expected drawn text containing {needle:?}; saw: {sample:?}")
            })
            .1
            .center();
        self.click(pos);
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.to_string())]);
        self.frame(Vec::new());
    }

    fn digit(&mut self, key: egui::Key, text: &str) {
        self.frame(vec![key_down(key), egui::Event::Text(text.to_owned())]);
        self.frame(Vec::new());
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

    fn cmd_s(&mut self) {
        let mods = egui::Modifiers {
            command: true,
            ..Default::default()
        };
        self.frame(vec![press(egui::Key::S, mods)]);
        self.frame(Vec::new());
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
}

#[test]
fn model_view_cards_add_join_profile_and_materialise_to_first_class_spine_step() {
    let dir = fresh_dir("world-cities-e2e");
    write_world_cities_countries_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // 1. Model view opens with Stage::Model active and cards showing up to 4
    //    prioritised columns (`country` on world_cities, `name` on countries).
    assert_eq!(
        win.app.ribbon().selected,
        RibbonPick::Stage(Stage::Model),
        "Model view must open with the Model stage tab active"
    );
    {
        let pane = win.app.model_pane().unwrap();
        let cities_card = pane
            .layout()
            .cards
            .iter()
            .find(|c| c.dataset == "world_cities")
            .expect("world_cities card present");
        assert_eq!(cities_card.columns.len(), 4);
        assert!(
            cities_card.columns.iter().any(|c| c.name == "country"),
            "world_cities card must prioritise country column: {:?}",
            cities_card.columns
        );
        assert_eq!(cities_card.more_columns, 2);

        let countries_card = pane
            .layout()
            .cards
            .iter()
            .find(|c| c.dataset == "countries")
            .expect("countries card present");
        assert_eq!(countries_card.columns.len(), 4);
        assert!(
            countries_card.columns.iter().any(|c| c.name == "name"),
            "countries card must prioritise name column: {:?}",
            countries_card.columns
        );
        assert_eq!(countries_card.more_columns, 1);

        // Always-visible `+ Add join` in Diagram header.
        let add_btn = pane
            .drawn()
            .header_buttons
            .iter()
            .find(|b| b.label == "+ Add join")
            .expect("+ Add join header button in Diagram view");
        assert!(!add_btn.dimmed, "+ Add join enabled for 2-table model");
    }

    // 2. Always-visible `+ Add join` in List view and Organise joins (on 0-join model).
    win.digit(egui::Key::Num2, "2");
    assert_eq!(win.app.model_pane().unwrap().view, ModelView::List);
    {
        let drawn = win.app.model_pane().unwrap().drawn();
        assert!(
            drawn
                .header_buttons
                .iter()
                .any(|b| b.label == "+ Add join" && !b.dimmed),
            "+ Add join must stay visible and enabled in List view"
        );
        assert!(
            drawn.list_sections.iter().any(|s| s == "Joins (0)")
                && drawn.list_sections.iter().any(|s| s == "Tables (2)"),
            "List view must render Joins (0) and Tables (2), got {:?}",
            drawn.list_sections
        );
    }

    // Organise joins on a 0-join model exposes the inline `+ Add join` builder.
    win.app.open_organise_joins(&win.ctx.clone());
    win.frame(Vec::new());
    let organise_drawn = win
        .app
        .organise_joins_drawn()
        .expect("Organise joins sheet drew on 0-join model");
    assert!(
        organise_drawn.add_button.is_some(),
        "Organise joins must show inline + Add join builder even with 0 joins"
    );
    win.key(egui::Key::Escape);

    // 3. Switch back to Diagram and drag from `world_cities.country` port to
    //    `countries.name` column to create the exact join directly on the canvas.
    win.digit(egui::Key::Num1, "1");
    assert_eq!(win.app.model_pane().unwrap().view, ModelView::Diagram);
    let (from_mid, from_port, to_mid) = {
        let pane = win.app.model_pane().unwrap();
        let origin = pane.drawn().diagram.expect("diagram rect").min;
        let cities = pane
            .layout()
            .cards
            .iter()
            .find(|c| c.dataset == "world_cities")
            .expect("world_cities card");
        let countries = pane
            .layout()
            .cards
            .iter()
            .find(|c| c.dataset == "countries")
            .expect("countries card");
        let (px, py) = card_port_point(cities, Some("country"), PortSide::Right);
        let from_mid = origin + egui::vec2((cities.x + cities.width / 2.0) as f32, py as f32);
        let from_port = origin + egui::vec2(px as f32, py as f32);
        let (_, ty) = card_port_point(countries, Some("name"), PortSide::Left);
        let to_mid = origin + egui::vec2((countries.x + countries.width / 2.0) as f32, ty as f32);
        (from_mid, from_port, to_mid)
    };
    win.frame(vec![egui::Event::PointerMoved(from_mid)]);
    win.frame(vec![
        egui::Event::PointerMoved(from_port),
        button(from_port, true),
    ]);
    win.frame(vec![egui::Event::PointerMoved(
        from_port + (to_mid - from_port) / 2.0,
    )]);
    win.frame(vec![egui::Event::PointerMoved(to_mid)]);
    win.frame(vec![button(to_mid, false)]);
    win.frame(Vec::new());

    let rel_name = {
        let pane = win.app.model_pane().unwrap();
        let rel = pane
            .model
            .relationships
            .iter()
            .find(|r| {
                r.from == "world_cities"
                    && r.to == "countries"
                    && r.from_columns == vec!["country".to_string()]
                    && r.to_columns == vec!["name".to_string()]
            })
            .expect("drag created world_cities.country -> countries.name join");
        assert_eq!(
            pane.focus.selected,
            Some(Selection::Relationship(rel.name.clone())),
            "newly dragged join is selected immediately"
        );
        rel.name.clone()
    };

    // 4. Bottom-docked Join Profile workbench shows both left and right
    //    unmatched country keys.
    let profile_ready = win.wait_until(Duration::from_secs(60), |app| {
        app.join_workbench_drawn()
            .and_then(|d| d.verification_badge.as_deref())
            .is_some()
    });
    assert!(profile_ready, "Join Profile never arrived in Model view");
    let wb = win
        .app
        .join_workbench_drawn()
        .expect("Join Profile workbench drew");
    for expected_left in [
        "United States",
        "United Kingdom",
        "Netherlands",
        "No country found for alpha-2 code: XK",
    ] {
        assert!(
            wb.left_unmatched_keys.iter().any(|k| k == expected_left),
            "expected left unmatched key {expected_left:?}, got {:?}",
            wb.left_unmatched_keys
        );
    }
    for expected_right in [
        "United States of America",
        "United Kingdom of Great Britain and Northern Ireland",
        "Netherlands (Kingdom of the)",
        "Antarctica",
    ] {
        assert!(
            wb.right_unmatched_keys.iter().any(|k| k == expected_right),
            "expected right unmatched key {expected_right:?}, got {:?}",
            wb.right_unmatched_keys
        );
    }

    // 5. Click `Materialise as Protocol step ->` to record & run a real arc
    //    step as a first-class clickable Spine node supporting downstream
    //    filters and charts.
    let mat_rect = wb
        .action_buttons
        .iter()
        .find(|(label, _)| label == "Materialise as Protocol step ->")
        .map(|(_, r)| *r)
        .expect("Materialise as Protocol step -> button drew");
    win.click(mat_rect.center());
    win.frame(Vec::new());

    let step_name = win
        .app
        .model_grid_table()
        .expect("materialised join opened as first-class table")
        .to_string();
    assert_eq!(step_name, "world_cities_joined_countries");
    assert!(
        win.app
            .model_pane()
            .unwrap()
            .model
            .relationships
            .iter()
            .find(|r| r.name == rel_name)
            .and_then(|r| r.meta.materialised_step.as_deref())
            == Some(step_name.as_str()),
        "model.ossie.yaml links relationship to materialised step"
    );
    let manifest = arc::spec::Manifest::load(&proto_dir).expect("load manifest");
    assert!(
        manifest
            .top_level_steps()
            .iter()
            .any(|s| s.name == step_name),
        "materialised join step {step_name} recorded in arcform.yaml"
    );

    // Chart opens cleanly over the materialised join step, and returning to
    // Grid supports recording a downstream filter directly off the join step.
    assert!(
        win.verb(brightfield_keys::activity::SHOW_CHART),
        "Chart activity succeeds over materialised join step"
    );
    assert!(
        win.verb(brightfield_keys::activity::SHOW_GRID),
        "Grid activity returns to materialised join step"
    );

    // Downstream filter recorded directly off the materialised join step.
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("population > 1000000".to_string()),
            order: None,
        });
    win.frame(Vec::new());
    win.cmd_s();
    let manifest_after_filter =
        arc::spec::Manifest::load(&proto_dir).expect("load manifest after filter");
    assert!(
        manifest_after_filter
            .top_level_steps()
            .iter()
            .any(|s| s.name == format!("{step_name}_filtered_by_population")),
        "downstream filter over materialised join step recorded in arcform.yaml: {:?}",
        manifest_after_filter
            .top_level_steps()
            .iter()
            .map(|s| &s.name)
            .collect::<Vec<_>>()
    );
}

#[test]
fn grid_join_syncs_base_tables_to_model_appends_distinct_keys_and_skips_derived() {
    let dir = fresh_dir("flights-airports-sync");
    write_flights_airports_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Helper: open `flights` in Grid, start `&` join to `airports`, set SQL
    // equality condition `flights.<col> = airports.code`, press Enter + Cmd+S.
    let commit_grid_join = |win: &mut TestWin, col: &str| {
        assert!(
            win.app
                .open_model_in_grid(&win.ctx.clone(), &Selection::Dataset("flights".into())),
            "open flights in Grid"
        );
        let _ = win.verb(brightfield_keys::activity::SHOW_GRID);
        let spec = brightfield_shell::operation_ui::by_verb("join-tables")
            .expect("join-tables operation spec");
        let ctx = win.ctx.clone();
        let deadline = Instant::now() + Duration::from_secs(60);
        while win.app.spine_pick().is_none() {
            let _ = win
                .app
                .start_operation_spec(&ctx, spec, spec.starts[0], None);
            win.frame(Vec::new());
            assert!(
                Instant::now() < deadline,
                "spine pick never opened for join-tables"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        let cols_loaded = win.wait_until(Duration::from_secs(60), |app| {
            app.spine_pick()
                .is_some_and(|p| p.candidates().iter().all(|c| c.columns.is_some()))
        });
        assert!(cols_loaded, "spine pick columns loaded");
        win.key(egui::Key::Enter);
        let making_open = win.wait_until(Duration::from_secs(60), |app| {
            app.chart_doc().making().is_some() && app.join_workbench_drawn().is_some()
        });
        assert!(making_open, "join draft workbench opened");

        // Open Advanced SQL condition and type `flights.<col> = airports.code`.
        win.click_text("Advanced SQL");
        let cond_rect = win
            .ctx
            .read_response(egui::Id::new(
                brightfield_shell::operation_ui::join_tables::CONDITION_FIELD,
            ))
            .expect("condition field drew")
            .rect;
        win.click(cond_rect.center());
        let cmd = egui::Modifiers {
            command: true,
            ..Default::default()
        };
        win.frame(vec![press(egui::Key::A, cmd)]);
        win.frame(vec![key_down(egui::Key::Backspace)]);
        win.type_text(&format!("flights.{col} = airports.code"));
        let preview_ready = win.wait_until(Duration::from_secs(60), |app| {
            app.chart_doc().making().is_some_and(|m| {
                m.draft
                    .value("condition")
                    .is_some_and(|c| c.contains(&format!("flights.{col}")))
                    && m.answer.is_some()
            })
        });
        assert!(preview_ready, "join draft preview ready for flights.{col}");
        // Click Commit / press Enter outside the TextEdit to keep the join draft.
        let commit_rect = win.app.join_workbench_drawn().and_then(|d| {
            d.action_buttons
                .iter()
                .find(|(l, _)| l.contains("Keep") || l.contains("Join"))
                .map(|(_, r)| *r)
        });
        if let Some(r) = commit_rect {
            win.click(r.center());
        } else {
            win.key(egui::Key::Enter);
        }
        win.cmd_s();
        assert!(win.app.back_to_model(), "return to Model view after save");
        win.frame(Vec::new());
    };

    // 1. Commit `flights.origin = airports.code` -> synced into model.ossie.yaml.
    commit_grid_join(&mut win, "origin");
    let m1 = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie after origin join");
    assert_eq!(m1.relationships.len(), 1);
    assert_eq!(m1.relationships[0].from, "flights");
    assert_eq!(m1.relationships[0].to, "airports");
    assert_eq!(m1.relationships[0].from_columns, vec!["origin"]);
    assert_eq!(m1.relationships[0].to_columns, vec!["code"]);
    assert!(m1.relationships[0].meta.materialised_step.is_some());

    // 2. Commit `flights.dest = airports.code` -> appended as a second distinct
    //    relationship without overwriting `origin`.
    commit_grid_join(&mut win, "dest");
    let m2 = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie after dest join");
    assert_eq!(
        m2.relationships.len(),
        2,
        "distinct key pair flights.dest -> airports.code must append rather than overwrite: {:?}",
        m2.relationships
    );
    assert!(m2
        .relationships
        .iter()
        .any(|r| r.from_columns == vec!["origin"] && r.to_columns == vec!["code"]));
    assert!(m2
        .relationships
        .iter()
        .any(|r| r.from_columns == vec!["dest"] && r.to_columns == vec!["code"]));

    // 3. Upserting an existing `(from, to, from_columns, to_columns)` pair
    //    updates in place without adding a duplicate relationship.
    let origin_header = brightfield_shell::join_sql::BrightfieldJoinHeader {
        left_table: "flights".into(),
        right_table: "airports".into(),
        kind: "inner".into(),
        left_columns: vec!["origin".into()],
        right_columns: vec!["code".into()],
        using_layout: false,
        condition: None,
        prefix: None,
        left_clean_step: None,
        right_clean_step: None,
        key_cleaning: None,
    };
    let synced_upsert = brightfield_shell::join_sync::sync_grid_join_to_model(
        &proto_dir,
        m1.relationships[0]
            .meta
            .materialised_step
            .as_deref()
            .unwrap(),
        &origin_header,
    )
    .expect("upsert existing relationship");
    assert!(synced_upsert);
    let m3 = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie after upsert");
    assert_eq!(m3.relationships.len(), 2, "upsert must not duplicate");
    assert_eq!(
        m3.relationships
            .iter()
            .find(|r| r.from_columns == vec!["origin"])
            .and_then(|r| r.meta.join_kind.as_deref()),
        Some("inner"),
        "upsert updates join_kind in place"
    );

    // 4. Joining over a derived step (`flights_filtered`, not a base dataset in
    //    model.ossie.yaml) skips model sync cleanly without error.
    let filter_req = StepRequest {
        long_name: "filter-rows".into(),
        on: Some("flights".into()),
        reads: Vec::new(),
        args: vec![("where".into(), "distance > 700".into())],
    };
    operation::record_step(&runner(), &proto_dir, "flights_filtered", &filter_req)
        .expect("record derived flights_filtered step");
    let derived_header = brightfield_shell::join_sql::BrightfieldJoinHeader {
        left_table: "flights_filtered".into(),
        right_table: "airports".into(),
        kind: "left".into(),
        left_columns: vec!["origin".into()],
        right_columns: vec!["code".into()],
        using_layout: false,
        condition: None,
        prefix: None,
        left_clean_step: None,
        right_clean_step: None,
        key_cleaning: None,
    };
    let synced_derived = brightfield_shell::join_sync::sync_grid_join_to_model(
        &proto_dir,
        "flights_filtered_joined_airports",
        &derived_header,
    )
    .expect("derived-step join skips model sync without error");
    assert!(
        !synced_derived,
        "join over derived step must skip model.ossie.yaml sync"
    );
    let m4 = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie after derived skip");
    assert_eq!(m4.relationships.len(), 2);
}

#[test]
fn dropping_materialised_join_with_saved_table_dashboard_keeps_step_and_sql() {
    let dir = fresh_dir("drop-join-guarded-by-dashboard");
    write_world_cities_countries_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Ensure a materialised join exists between world_cities and countries.
    let rel_name = if let Some(existing) = win
        .app
        .model_pane()
        .unwrap()
        .model
        .relationships
        .first()
        .map(|r| r.name.clone())
    {
        existing
    } else {
        let pane = win.app.model_pane_mut().expect("model pane open");
        let updated = brightfield_ossie::apply(
            &pane.model,
            &brightfield_ossie::Edit::AddJoin {
                from: "world_cities".into(),
                to: "countries".into(),
                from_columns: vec!["country".into()],
                to_columns: vec!["name".into()],
            },
        )
        .expect("add world_cities -> countries relationship");
        let name = updated
            .relationships
            .last()
            .expect("added relationship")
            .name
            .clone();
        pane.adopt_model_update(updated)
            .expect("persist added relationship");
        win.frame(Vec::new());
        name
    };

    assert!(
        win.app
            .open_model_in_grid(&win.ctx.clone(), &Selection::Relationship(rel_name.clone()),),
        "materialise join and open in grid"
    );
    let step_name = win
        .app
        .model_grid_table()
        .expect("materialised join step name")
        .to_string();
    assert!(win.app.back_to_model());
    win.frame(Vec::new());

    // Save a dashboard for the materialised join under `dashboards/tables/<step>.yaml`.
    let table_dash = brightfield_model::panel_capture::table_dashboard_file(&proto_dir, &step_name);
    std::fs::create_dir_all(table_dash.parent().expect("tables dir")).expect("mkdir tables");
    std::fs::write(
        &table_dash,
        format!(
            "data:\n  opened:\n    file: .grid/{step_name}.parquet\nplot:\n  - mark: barY\n    data:\n      from: opened\n    x: country\n    y: count\n"
        ),
    )
    .expect("write table dashboard");

    let manifest_before = arc::spec::Manifest::load(&proto_dir).expect("manifest before drop");
    let sql_rel = manifest_before
        .top_level_steps()
        .iter()
        .find(|s| s.name == step_name)
        .and_then(|s| s.sql.clone())
        .expect("materialised join step has SQL path");
    let sql_path = proto_dir.join(&sql_rel);
    assert!(sql_path.is_file(), "join SQL file exists before drop");

    // Drop the join via ModelPane (as List view / Organise Drop does).
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Drop(rel_name.clone()),
    );
    win.frame(Vec::new());

    // 1. Relationship is removed from model.ossie.yaml.
    let disk_model = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie after drop");
    assert!(
        !disk_model.relationships.iter().any(|r| r.name == rel_name),
        "dropped relationship must be removed from model.ossie.yaml"
    );

    // 2. Materialised step remains in arcform.yaml and its SQL file stays intact.
    let manifest_after = arc::spec::Manifest::load(&proto_dir).expect("manifest after drop");
    assert!(
        manifest_after.top_level_steps().iter().any(|s| s.name == step_name),
        "materialised join step {step_name} must remain in arcform.yaml when a saved dashboard reads it"
    );
    assert!(
        sql_path.is_file(),
        "materialised join SQL file {} must stay intact",
        sql_path.display()
    );
}

#[test]
fn drop_relationship_and_step_refused_by_fold_leaves_protocol_step_intact() {
    let dir = fresh_dir("drop-fold-guard");
    write_world_cities_countries_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    // Create and materialise a join between `world_cities` and `countries`.
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::AddJoin {
            from: "world_cities".into(),
            to: "countries".into(),
            from_columns: vec!["country".into()],
            to_columns: vec!["name".into()],
        }),
    );
    win.frame(Vec::new());
    let rel_name = win.app.model_pane().unwrap().model.relationships[0]
        .name
        .clone();
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::MaterialiseJoin(rel_name.clone()),
    );
    win.frame(Vec::new());
    let step_name = win
        .app
        .model_grid_table()
        .expect("materialised join step name")
        .to_string();
    assert!(win.app.back_to_model());
    win.frame(Vec::new());

    // Fold `world_cities` into `countries` over that sole relationship so
    // `Edit::DropJoin` refuses until `world_cities` is unfolded.
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::Fold {
            dataset: "world_cities".into(),
            into: "countries".into(),
        }),
    );
    win.frame(Vec::new());
    assert_eq!(
        win.app
            .model_pane()
            .unwrap()
            .model
            .datasets
            .iter()
            .find(|d| d.name == "world_cities")
            .and_then(|d| d.meta.folded_into.as_deref()),
        Some("countries"),
        "expected world_cities to be folded into countries"
    );

    // Select the join in Model view to dock the workbench, let any toast from
    // the fold run clear so it does not cover the bottom-right Drop button,
    // click Drop, let the confirmation bar paint, then choose `Also remove step`.
    win.time += 15.0;
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::InspectJoin(rel_name.clone()),
    );
    win.frame(Vec::new());
    let drop_rect = win
        .app
        .join_workbench_drawn()
        .and_then(|d| {
            d.action_buttons
                .iter()
                .find(|(label, _)| label == "Drop")
                .map(|(_, r)| *r)
        })
        .expect("Drop button drew in Model workbench");
    win.click(drop_rect.center());
    win.frame(Vec::new());
    win.click_text(&format!("Also remove step {step_name}"));
    win.frame(Vec::new());

    // 1. Protocol step and SQL file are untouched because DropJoin refused first.
    let manifest = arc::spec::Manifest::load(&proto_dir).expect("manifest after refused drop");
    let step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name == step_name)
        .expect("materialised join step must remain in arcform.yaml when DropJoin is refused");
    assert!(
        proto_dir
            .join(step.sql.as_deref().expect("sql path"))
            .is_file(),
        "materialised join SQL file must remain on disk"
    );

    // 2. Relationship remains in model.ossie.yaml.
    let disk_model = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie");
    assert!(
        disk_model.relationships.iter().any(|r| r.name == rel_name),
        "refused drop must keep relationship in model.ossie.yaml"
    );

    // 3. Refusal toast was surfaced to the analyst.
    let toast_text = win
        .text_rects
        .iter()
        .map(|(t, _)| t.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        toast_text.to_ascii_lowercase().contains("unfold"),
        "expected error toast mentioning unfold, got: {toast_text}"
    );
}

#[test]
fn dropping_materialised_join_from_model_action_keeps_protocol_step() {
    let dir = fresh_dir("drop-keeps-step");
    write_world_cities_countries_folder(&dir);
    let mut win = TestWin::open_model_folder(&dir);
    let proto_dir = win.app.model_pane().unwrap().protocol.dir.clone();

    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Edit(brightfield_ossie::Edit::AddJoin {
            from: "world_cities".into(),
            to: "countries".into(),
            from_columns: vec!["country".into()],
            to_columns: vec!["name".into()],
        }),
    );
    win.frame(Vec::new());
    let rel_name = win.app.model_pane().unwrap().model.relationships[0]
        .name
        .clone();
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::MaterialiseJoin(rel_name.clone()),
    );
    win.frame(Vec::new());
    let step_name = win
        .app
        .model_grid_table()
        .expect("materialised join step name")
        .to_string();
    assert!(win.app.back_to_model());
    win.frame(Vec::new());

    // Dropping a materialised join via ModelAction::Drop (edge context menu,
    // List view, drop-join key, or Organise joins) removes only the
    // relationship and leaves the Protocol step intact unless the analyst
    // explicitly removes it in the workbench confirmation bar.
    win.app.perform_model_action(
        &win.ctx.clone(),
        brightfield_shell::model_inspector::ModelAction::Drop(rel_name.clone()),
    );
    win.frame(Vec::new());

    let disk_model = brightfield_ossie::read(
        &std::fs::read_to_string(proto_dir.join("model.ossie.yaml")).expect("read model.ossie"),
    )
    .expect("parse model.ossie");
    assert!(
        !disk_model.relationships.iter().any(|r| r.name == rel_name),
        "relationship must be removed from model.ossie.yaml"
    );

    let manifest = arc::spec::Manifest::load(&proto_dir).expect("manifest after drop");
    let step = manifest
        .top_level_steps()
        .iter()
        .find(|s| s.name == step_name)
        .expect("materialised step must remain in arcform.yaml on non-workbench Drop");
    assert!(
        proto_dir
            .join(step.sql.as_deref().expect("sql path"))
            .is_file(),
        "materialised join SQL file must stay on disk"
    );
}
