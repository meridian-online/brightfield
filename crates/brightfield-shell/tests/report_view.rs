//! Read-only Report preview canvas (`CanvasHolds::Report`): background worker
//! page rendering, failed-guard banner, unrun/failed-run status panel with Run
//! Protocol, and automatic refresh when editing the report or re-running the
//! Protocol.

use crate::support::agent_protocol;

use std::path::Path;
use std::time::{Duration, Instant};

use agent_protocol::{copied_fixture, ran_fixture, run_protocol, FETCHED_DATA};
use brightfield_protocol::layout::Flow;
use brightfield_protocol::report_file::report_node_id;
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::overlays::{AskedBefore, CloseAnswer};
use brightfield_shell::run::{self, Runner};
use brightfield_shell::spine::{Place, SpineWidth};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
use brightfield_workbench::arrangement::NAVIGATOR_RAIL;

const CO2: &str = "co2-per-capita";
const DEFAULT_WINDOW: (f32, f32) = (1280.0, 820.0);

fn isolated_app_dirs() -> &'static Path {
    static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = tempfile::Builder::new()
            .prefix("bf-report-view-app-")
            .tempdir()
            .expect("app temp root");
        let config = root.path().join("config");
        let protocols = root.path().join("protocols");
        let history = root.path().join("history");
        std::fs::create_dir_all(&config).expect("config dir");
        std::fs::create_dir_all(&protocols).expect("protocols dir");
        std::fs::create_dir_all(&history).expect("history dir");
        std::env::set_var(brightfield_shell::startup::CONFIG_DIR_VAR, &config);
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            &protocols,
        );
        root
    })
    .path()
}

fn manifest(dir: &Path) -> String {
    dir.join("arcform.yaml").to_string_lossy().into_owned()
}

fn collect_text(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Text(text) => out.push((
            text.galley.text().to_owned(),
            text.galley.rect.translate(text.pos.to_vec2()),
        )),
        egui::Shape::Vec(shapes) => {
            for child in shapes {
                collect_text(child, out);
            }
        }
        _ => {}
    }
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    screen: egui::Rect,
    texts: Vec<String>,
    text_rects: Vec<(String, egui::Rect)>,
}

impl Window {
    fn empty() -> Self {
        let history = isolated_app_dirs().join("history");
        let mut win = Self {
            app: MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(history))),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1),
            ),
            texts: Vec::new(),
            text_rects: Vec::new(),
        };
        win.settle();
        win
    }

    fn open(dir: &Path) -> Self {
        let history = isolated_app_dirs().join("history");
        let boot = Boot::open(&manifest(dir), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("{} did not open: {e}", dir.display()));
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(history))),
            ctx: egui::Context::default(),
            screen: egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1),
            ),
            texts: Vec::new(),
            text_rects: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text_rects = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text_rects);
        }
        self.texts = text_rects.iter().map(|(t, _)| t.clone()).collect();
        self.text_rects = text_rects;
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(true), button(false)]);
        self.settle();
    }

    fn key(&mut self, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.settle();
    }

    fn press(&mut self, modifiers: egui::Modifiers, key: egui::Key) {
        self.run(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    fn drew(&self, needle: &str) -> bool {
        self.texts.iter().any(|t| t.contains(needle))
    }

    fn text_at(&self, exact: &str) -> egui::Rect {
        self.text_rects
            .iter()
            .find(|(t, _)| t == exact)
            .map(|(_, r)| *r)
            .unwrap_or_else(|| panic!("no {exact:?} drawn in {:?}", self.texts))
    }

    fn select_report_in_spine(&mut self, report_label: &str) {
        if self.app.rail_is_collapsed(NAVIGATOR_RAIL) {
            let toggle = self
                .app
                .rail_collapse_rect(NAVIGATOR_RAIL)
                .expect("navigator rail collapse button drawn");
            self.click(toggle.center());
        }
        if self.app.spine_width() != SpineWidth::List {
            self.press(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::B,
            );
        }
        let center = self
            .app
            .spine_rows()
            .iter()
            .find(|r| r.kind == "report" || r.label == report_label)
            .unwrap_or_else(|| panic!("no report row in spine: {:?}", self.app.spine_rows()))
            .rect
            .center();
        self.click(center);
    }

    fn wait_until(&mut self, timeout: Duration, mut pred: impl FnMut(&Self) -> bool) {
        let deadline = Instant::now() + timeout;
        loop {
            self.run(Vec::new());
            if pred(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for condition; texts: {:?}",
                self.texts
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_report_settled(&mut self, timeout: Duration) {
        self.wait_until(timeout, |w| !w.app.report_preview_loading());
        self.settle();
    }
}

fn mutate_co2_per_capita(dir: &Path, replacements: &[(&str, &str, &str)]) {
    let csv_path = dir.join(FETCHED_DATA);
    let csv = std::fs::read_to_string(&csv_path).expect("CSV reads");
    let mut lines = csv.lines();
    let header = lines.next().expect("CSV has header");
    let cols: Vec<&str> = header.split(',').collect();
    let iso_col = cols
        .iter()
        .position(|&c| c == "iso_code")
        .expect("iso_code");
    let year_col = cols.iter().position(|&c| c == "year").expect("year");
    let val_col = cols
        .iter()
        .position(|&c| c == "co2_per_capita")
        .expect("co2_per_capita");

    let mut out = String::with_capacity(csv.len() + 64);
    out.push_str(header);
    out.push('\n');
    let mut matched = vec![false; replacements.len()];

    for line in lines {
        if line.is_empty() {
            continue;
        }
        let mut fields: Vec<&str> = line.split(',').collect();
        for (idx, (iso, year, new_val)) in replacements.iter().enumerate() {
            if fields.get(iso_col) == Some(iso) && fields.get(year_col) == Some(year) {
                fields[val_col] = new_val;
                matched[idx] = true;
            }
        }
        out.push_str(&fields.join(","));
        out.push('\n');
    }
    assert!(matched.iter().all(|&m| m));
    std::fs::write(&csv_path, out).expect("CSV writes");
}

#[test]
fn selecting_report_node_renders_preview_pages_on_worker() {
    let ran = ran_fixture(CO2);
    let mut win = Window::open(&ran.dir);

    let report_id = report_node_id("co2_per_capita", "report");
    win.select_report_in_spine("report");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Report {
            node: report_id.clone(),
        }
    );
    assert!(
        win.app
            .open_places()
            .places()
            .contains(&Place::Report(report_id.clone())),
        "Report place must open: {:?}",
        win.app.open_places().places()
    );
    assert!(
        win.app
            .places_drawn()
            .iter()
            .any(|p| p.label.ends_with(" · Report") && p.current),
        "open places must show '<title> · Report': {:?}",
        win.app.places_drawn()
    );

    win.wait_report_settled(Duration::from_secs(30));
    let n = win.app.report_page_count();
    assert!(n >= 1, "expected at least 1 rendered preview page");
    assert_eq!(win.app.report_page_sizes().len(), n);
    assert!(
        win.drew(&format!("Page 1 of {n}")),
        "expected 'Page 1 of {n}' counter in {:?}",
        win.texts
    );
    assert!(
        win.drew("Export report as PDF"),
        "expected Export report as PDF control in {:?}",
        win.texts
    );
    assert!(
        win.drew("Reveal file"),
        "expected Reveal file control in {:?}",
        win.texts
    );

    // Zoom controls (+ / Fit) update the percentage readout cleanly.
    let zoom_pct = |texts: &[String]| -> String {
        texts
            .iter()
            .find(|t| t.ends_with('%') && t.trim_end_matches('%').parse::<u32>().is_ok())
            .cloned()
            .unwrap_or_else(|| panic!("no zoom percentage readout in {texts:?}"))
    };
    let initial_zoom = zoom_pct(&win.texts);
    let plus_btn = win.text_at("+");
    win.click(plus_btn.center());
    let zoomed = zoom_pct(&win.texts);
    assert_ne!(
        zoomed, initial_zoom,
        "clicking + must increase zoom readout"
    );
    let fit_btn = win.text_at("Fit");
    win.click(fit_btn.center());
    assert_eq!(
        zoom_pct(&win.texts),
        initial_zoom,
        "clicking Fit must restore fit-width zoom readout"
    );

    // Esc returns cleanly from Report preview over panel tiles and resets Report state.
    win.key(egui::Key::Escape);
    assert_eq!(win.app.canvas_holds(), &CanvasHolds::Chart);
    assert_eq!(win.app.report_page_count(), 0);

    // Quick Open (Cmd+P) also opens the Report node into CanvasHolds::Report.
    let mut quick_win = Window::open(&ran.dir);
    quick_win.press(egui::Modifiers::COMMAND, egui::Key::P);
    quick_win.type_text("report");
    quick_win.key(egui::Key::Enter);
    assert_eq!(
        quick_win.app.canvas_holds(),
        &CanvasHolds::Report { node: report_id }
    );
}

#[test]
fn failed_guard_shows_inline_banner_in_report_preview() {
    let ran = ran_fixture(CO2);
    mutate_co2_per_capita(&ran.dir, &[("JPN", "2024", "12.500")]);
    let rerun = run_protocol(&ran.dir);
    assert!(rerun.succeeded);

    let mut win = Window::open(&ran.dir);
    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(30));

    assert!(
        win.app.report_page_count() >= 1,
        "preview pages still render when severity: warn guard fails"
    );
    assert!(
        win.drew("every_g7_below_1990"),
        "banner must name failed guard: {:?}",
        win.texts
    );
    assert!(
        win.drew("1 row"),
        "banner must include failing row count: {:?}",
        win.texts
    );
    assert!(
        win.drew(
            "The report claims every G7 country emits less CO2 per person than it did in 1990"
        ),
        "banner must show risk line: {:?}",
        win.texts
    );
}

#[test]
fn failed_or_unrun_protocol_shows_status_panel_with_run_action() {
    // 1. Unrun Protocol shows status panel with Run Protocol and zero stale pages.
    let unrun = copied_fixture(CO2);
    let mut win = Window::open(&unrun.dir);
    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(15));

    assert_eq!(
        win.app.report_page_count(),
        0,
        "unrun Protocol must render no stale pages"
    );
    assert!(
        win.drew("Run Protocol"),
        "status panel must offer Run Protocol: {:?}",
        win.texts
    );

    // Clicking Run Protocol triggers a run and refreshes into rendered pages.
    let run_btn = win.text_at("Run Protocol");
    win.click(run_btn.center());
    win.wait_until(Duration::from_secs(45), |w| {
        !w.app.run_in_progress()
            && !w.app.report_preview_loading()
            && w.app.report_page_count() >= 1
    });

    // 2. Failed run after a prior green run clears stale pages and offers Run Protocol.
    let failed = ran_fixture(CO2);
    let mut fail_win = Window::open(&failed.dir);
    fail_win.select_report_in_spine("report");
    fail_win.wait_report_settled(Duration::from_secs(30));
    assert!(fail_win.app.report_page_count() >= 1);

    std::fs::write(
        failed.dir.join("models/02_clean_co2_per_capita.sql"),
        "CREATE OR REPLACE TABLE \"clean_co2_per_capita\" AS SELECT missing_col FROM raw_owid_co2",
    )
    .expect("write failing SQL");
    let broken_run = run::arc_with_args(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        &failed.dir,
        &["run"],
    );
    assert!(!broken_run.succeeded);

    fail_win.wait_until(Duration::from_secs(20), |w| {
        !w.app.report_preview_loading() && w.app.report_page_count() == 0
    });
    fail_win.settle();
    assert_eq!(
        fail_win.app.report_page_count(),
        0,
        "failed run must clear stale pages"
    );
    assert!(
        fail_win.drew("Run Protocol"),
        "failed run status panel must expose Run Protocol: {:?}",
        fail_win.texts
    );
}

#[test]
fn editing_report_or_rerunning_protocol_refreshes_preview() {
    let ran = ran_fixture(CO2);
    let mut win = Window::open(&ran.dir);
    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(30));

    let gen_1 = win.app.report_preview_generation();
    let hash_1 = win.app.report_page_pixel_hash();
    assert!(win.app.report_page_count() >= 1);
    let (hits_before, captures_before) = win.app.report_chart_cache_stats();
    assert!(
        captures_before >= 2,
        "initial render captured both CO2 charts"
    );

    // Edit report.md on disk -> automatic file-watcher refresh using chart cache.
    let report_path = ran.dir.join("report.md");
    let orig = std::fs::read_to_string(&report_path).expect("read report.md");
    let edited = format!(
        "---\ntitle: Refreshed CO2 Report\n---\n\n{orig}\n\nAdded summary note on territorial figures.\n"
    );
    std::fs::write(&report_path, edited).expect("write updated report.md");

    win.wait_until(Duration::from_secs(30), |w| {
        !w.app.report_preview_loading() && w.app.report_preview_generation() > gen_1
    });
    win.settle();

    let gen_2 = win.app.report_preview_generation();
    let hash_2 = win.app.report_page_pixel_hash();
    assert_ne!(
        hash_2, hash_1,
        "editing report.md must refresh rendered pages"
    );
    assert_eq!(
        win.app.report_preview_title().as_deref(),
        Some("Refreshed CO2 Report")
    );
    let (hits_after_edit, captures_after_edit) = win.app.report_chart_cache_stats();
    assert!(
        hits_after_edit > hits_before && captures_after_edit == captures_before,
        "editing report.md must reuse cached chart PNGs without re-capturing: hits {hits_before}->{hits_after_edit}, captures {captures_before}->{captures_after_edit}"
    );

    // Mutate data and re-run Protocol while Report stays open -> preview refreshes with new numbers.
    mutate_co2_per_capita(&ran.dir, &[("FRA", "2024", "0.500")]);
    run_protocol(&ran.dir);

    win.wait_until(Duration::from_secs(30), |w| {
        !w.app.report_preview_loading() && w.app.report_preview_generation() > gen_2
    });
    win.settle();

    let hash_3 = win.app.report_page_pixel_hash();
    assert_ne!(
        hash_3, hash_2,
        "re-running Protocol must refresh rendered pages"
    );
    let (_, captures_after_rerun) = win.app.report_chart_cache_stats();
    assert!(
        captures_after_rerun > captures_after_edit,
        "re-running Protocol with changed run_id must re-capture updated charts"
    );
}

#[test]
fn confined_restricted_report_renders_shipped_parquet_and_disables_run() {
    // 1. Restricted Protocol with `.results/*.parquet` + `.results/run-summary.json` and a
    //    poisoned `.duckdb` must render preview pages via confined mode without opening `.duckdb`.
    let ran = ran_fixture(CO2);
    let results_dir = ran.dir.join(".results");
    std::fs::create_dir_all(&results_dir).expect(".results dir");
    let summary = arc::spec::run_summary(&ran.dir).expect("run summary builds");
    std::fs::write(
        results_dir.join("run-summary.json"),
        serde_json::to_string_pretty(&summary).expect("serialises run summary"),
    )
    .expect("writes run-summary.json");
    let db = arc::spec::protocol_db_path(&ran.dir).expect("db path");
    {
        let conn = duckdb::Connection::open_in_memory().expect("duckdb");
        conn.execute_batch(&format!("ATTACH '{}' AS src (READ_ONLY);", db.display()))
            .expect("attaches db");
        for table in ["co2_per_capita_change", "clean_co2_per_capita"] {
            conn.execute_batch(&format!(
                "COPY src.{table} TO '{}' (FORMAT parquet);",
                results_dir.join(format!("{table}.parquet")).display()
            ))
            .expect("exports shipped parquet");
        }
    }
    // Overwrite `.duckdb` with unreadable garbage to prove confined preview never opens it.
    std::fs::write(&db, b"corrupt database bytes never opened in confined mode")
        .expect("poisons db");

    let mut win = Window::empty();
    win.app
        .open_queue()
        .push(OpenRequest::Path(ran.dir.join("arcform.yaml")));
    win.wait_until(Duration::from_secs(15), |w| w.app.restricted().is_some());
    win.settle();

    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(30));

    let n = win.app.report_page_count();
    assert!(n >= 1, "confined report must render preview pages");
    assert!(
        win.drew(&format!("Page 1 of {n}")),
        "confined report must render page counter: {:?}",
        win.texts
    );
    assert!(
        win.app.report_chart_cache_stats().1 >= 2,
        "confined preview must capture both charts from shipped Parquet"
    );

    // 2. Unrun restricted Protocol renders zero pages and disables Run Protocol.
    let unrun = copied_fixture(CO2);
    let mut unrun_win = Window::empty();
    unrun_win
        .app
        .open_queue()
        .push(OpenRequest::Path(unrun.dir.join("arcform.yaml")));
    unrun_win.wait_until(Duration::from_secs(15), |w| w.app.restricted().is_some());
    unrun_win.settle();

    unrun_win.select_report_in_spine("report");
    unrun_win.wait_report_settled(Duration::from_secs(15));

    assert_eq!(unrun_win.app.report_page_count(), 0);
    assert!(
        unrun_win.drew("Run Protocol"),
        "restricted status panel must show unavailable Run Protocol control: {:?}",
        unrun_win.texts
    );
    let run_btn = unrun_win.text_at("Run Protocol");
    unrun_win.click(run_btn.center());
    assert!(
        !unrun_win.app.run_in_progress(),
        "clicking unavailable Run Protocol while restricted must not start a run"
    );
    let runs_dir = run::runs_dir(&unrun.dir);
    let run_count = std::fs::read_dir(&runs_dir).map_or(0, Iterator::count);
    assert_eq!(
        run_count, 0,
        "restricted Protocol must execute zero SQL runs"
    );
}

#[test]
fn switching_to_report_over_edited_draft_prompts_close_question() {
    agent_protocol::arc_stores();
    let tmp = tempfile::Builder::new()
        .prefix("bf-report-draft-")
        .tempdir()
        .expect("tempdir");
    let dir = tmp.path().join("draft_report_proto");
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::write(
        dir.join("arcform.yaml"),
        "name: draft_report_proto\nengine: duckdb\nsteps:\n  - name: numbers\n    sql: models/01_numbers.sql\n",
    )
    .expect("write manifest");
    std::fs::write(
        dir.join("models/01_numbers.sql"),
        "CREATE OR REPLACE TABLE numbers AS SELECT 1 AS x, 2 AS y UNION ALL SELECT 3, 4;\n",
    )
    .expect("write sql");
    std::fs::write(dir.join("report.md"), "# Numbers Report\n\nCount test.\n")
        .expect("write report.md");
    run_protocol(&dir);

    let mut win = Window::open(&dir);
    win.press(
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::N,
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app.pick_suggestion(&ctx, 0),
        "expected four-square suggestion to edit draft"
    );
    win.settle();
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }));
    assert!(win.app.has_unsaved_work());

    // Switching to Report with an edited draft must raise the close question and keep Draft up.
    win.select_report_in_spine("report");
    let question = win
        .app
        .close_question()
        .expect("close question must prompt before leaving an edited draft for Report");
    assert_eq!(question.before, AskedBefore::MovingNode);
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }));

    // Keep editing leaves the draft intact on canvas.
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.settle();
    assert!(win.app.close_question().is_none());
    assert!(matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }));

    // Answering Close without saving transitions to CanvasHolds::Report and renders pages.
    win.select_report_in_spine("report");
    assert!(win.app.close_question().is_some());
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    win.settle();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Report {
            node: report_node_id("draft_report_proto", "report"),
        }
    );
    win.wait_report_settled(Duration::from_secs(30));
    assert!(win.app.report_page_count() >= 1);
}
