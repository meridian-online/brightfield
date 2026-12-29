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
use brightfield_shell::run::{self, Runner};
use brightfield_shell::spine::{Place, SpineWidth};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, CanvasHolds, MeridianApp};
use brightfield_workbench::arrangement::NAVIGATOR_RAIL;

const CO2: &str = "co2-per-capita";
const DEFAULT_WINDOW: (f32, f32) = (1600.0, 820.0);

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
        Self::open_with_history(dir, Some(brightfield_protocol::HistoryStore::At(history)))
    }

    fn open_with_history(dir: &Path, history: Option<brightfield_protocol::HistoryStore>) -> Self {
        let boot = Boot::open(&manifest(dir), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("{} did not open: {e}", dir.display()));
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
                .keeping_history(history),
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

    fn open_exporting(dir: &Path, exports_dir: &Path) -> Self {
        let history = isolated_app_dirs().join("history");
        let boot = Boot::open(&manifest(dir), Flow::Vertical, None)
            .unwrap_or_else(|e| panic!("{} did not open: {e}", dir.display()));
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(history)))
                .exporting_files_to(exports_dir.to_path_buf()),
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

    fn click_now(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.run(vec![egui::Event::PointerMoved(at)]);
        self.run(vec![button(true), button(false)]);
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

    fn wait_report_export_settled(&mut self, timeout: Duration) -> usize {
        let deadline = Instant::now() + timeout;
        let mut frames = 0usize;
        while self.app.report_export_in_progress() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for report PDF export; texts: {:?}",
                self.texts
            );
            std::thread::sleep(Duration::from_millis(15));
            self.run(Vec::new());
            frames += 1;
        }
        self.settle();
        frames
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
    let current_place = win
        .app
        .open_places()
        .current()
        .and_then(|idx| win.app.open_places().places().get(idx));
    assert_eq!(
        current_place,
        Some(&Place::Report(report_id.clone())),
        "Report place must be current: {:?}",
        win.app.open_places().places()
    );
    assert!(
        win.app.places_drawn().is_empty(),
        "a lone open report place hides the open places strip: {:?}",
        win.app.places_drawn()
    );

    win.wait_report_settled(Duration::from_secs(90));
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
    win.wait_report_settled(Duration::from_secs(90));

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
    win.wait_report_settled(Duration::from_secs(90));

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
    win.wait_until(Duration::from_secs(90), |w| {
        !w.app.run_in_progress()
            && !w.app.report_preview_loading()
            && w.app.report_page_count() >= 1
    });

    // 2. Failed run after a prior green run clears stale pages and offers Run Protocol.
    let failed = ran_fixture(CO2);
    let mut fail_win = Window::open(&failed.dir);
    fail_win.select_report_in_spine("report");
    fail_win.wait_report_settled(Duration::from_secs(90));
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

    fail_win.wait_until(Duration::from_secs(90), |w| {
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
    win.wait_report_settled(Duration::from_secs(90));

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

    win.wait_until(Duration::from_secs(90), |w| {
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

    win.wait_until(Duration::from_secs(90), |w| {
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
    win.wait_until(Duration::from_secs(90), |w| w.app.restricted().is_some());
    win.settle();

    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(90));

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
    unrun_win.wait_until(Duration::from_secs(90), |w| w.app.restricted().is_some());
    unrun_win.settle();

    unrun_win.select_report_in_spine("report");
    unrun_win.wait_report_settled(Duration::from_secs(90));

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
fn switching_to_report_over_edited_draft_preserves_edits_in_versions_or_refuses_without_store() {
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

    // 1. Without a Versions history store, internal navigation to Report
    //    cannot preserve the edited draft, so it refuses with a warning banner
    //    and keeps Draft on canvas with no blocking close-question modal.
    let mut no_history = Window::open_with_history(&dir, None);
    no_history.press(
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        egui::Key::N,
    );
    let ctx = no_history.ctx.clone();
    assert!(
        no_history.app.pick_suggestion(&ctx, 0),
        "expected four-square suggestion to edit draft"
    );
    no_history.settle();
    assert!(matches!(
        no_history.app.canvas_holds(),
        CanvasHolds::Draft { .. }
    ));
    assert!(no_history.app.has_unsaved_work());

    no_history.select_report_in_spine("report");
    assert!(
        no_history.app.close_question().is_none(),
        "internal navigation to Report must not open a blocking close-question modal"
    );
    assert!(
        matches!(no_history.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "refusing navigation without a Versions store must keep the edited Draft on canvas"
    );
    let titles: Vec<&str> = no_history
        .app
        .notifications()
        .iter()
        .map(|n| n.title.as_str())
        .collect();
    assert!(
        titles.contains(&"Could not keep unsaved edits in Versions"),
        "refusing navigation without a Versions store must raise the Versions refusal banner; got: {titles:?}"
    );

    // 2. With a Versions history store configured, switching from an edited
    //    draft to Report saves the draft in Versions history and transitions
    //    directly to CanvasHolds::Report with no blocking modal.
    let history_root = tmp.path().join("versions-history");
    let mut win = Window::open_with_history(
        &dir,
        Some(brightfield_protocol::HistoryStore::At(history_root.clone())),
    );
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
    let draft_name = win.app.draft().expect("picked draft").name.clone();
    let draft_file = dir.join("charts").join(format!("{draft_name}.yaml"));

    win.select_report_in_spine("report");
    assert!(
        win.app.close_question().is_none(),
        "internal navigation to Report with Versions configured must not raise a modal"
    );
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Report {
            node: report_node_id("draft_report_proto", "report"),
        }
    );
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(history_root);
    let draft_entries = history
        .entries_for_file(&draft_file)
        .expect("read draft Versions history");
    assert!(
        draft_entries
            .iter()
            .any(|e| e.kind == brightfield_protocol::chart_history::HistoryKind::Unsaved),
        "switching to Report did not preserve the edited draft in Versions history: {draft_entries:?}"
    );
    win.wait_report_settled(Duration::from_secs(90));
    assert!(win.app.report_page_count() >= 1);
}

fn ribbon_tab_rect(win: &Window, pick: brightfield_shell::ribbon::RibbonPick) -> egui::Rect {
    win.app
        .ribbon_tab_rects()
        .iter()
        .find(|(p, _)| *p == pick)
        .map(|(_, rect)| *rect)
        .unwrap_or_else(|| panic!("no {pick:?} tab in {:?}", win.app.ribbon_tab_rects()))
}

fn ribbon_cmd_rect(win: &mut Window, longname: &str) -> egui::Rect {
    if let Some((_, rect)) = win
        .app
        .ribbon_command_rects()
        .iter()
        .find(|(name, _)| *name == longname)
    {
        return *rect;
    }
    let more = win.app.ribbon_overflow_rect().unwrap_or_else(|| {
        panic!(
            "no {longname:?} command in {:?} and no More overflow button",
            win.app.ribbon_command_rects()
        )
    });
    win.click(more.center());
    assert!(
        win.app.ribbon_overflow_open(),
        "clicking More did not open the overflow menu for {longname:?}"
    );
    let menu_rect = win
        .app
        .ribbon_overflow_menu_rect()
        .expect("open overflow menu recorded its rect");
    let label = brightfield_keys::registry()
        .into_iter()
        .find(|v| v.longname == longname)
        .map(|v| v.label)
        .unwrap_or_else(|| panic!("unknown verb {longname:?}"));
    let find_in_menu = |w: &Window| -> Option<egui::Rect> {
        w.text_rects
            .iter()
            .find(|(text, rect)| menu_rect.contains(rect.center()) && text == label)
            .map(|(_, rect)| *rect)
    };
    if let Some(rect) = find_in_menu(win) {
        return rect;
    }
    // Scroll the overflow menu popover if leading operations push the item below
    // its visible scroll viewport.
    win.run(vec![egui::Event::PointerMoved(menu_rect.center())]);
    for _ in 0..16 {
        win.run(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -48.0),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        }]);
        win.settle();
        if let Some(rect) = find_in_menu(win) {
            return rect;
        }
    }
    panic!(
        "overflow menu did not show {label:?} ({longname:?}) inside {menu_rect:?}; texts: {:?}",
        win.texts
    )
}

fn pdf_text(pdf: &[u8]) -> String {
    let text = pdf_extract::extract_text_from_mem(pdf).expect("the PDF's text reads");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn export_report_pdf_refusal_messages_match_protocol_state() {
    use brightfield_keys::ribbon::Stage;
    use brightfield_keys::Availability;
    use brightfield_shell::ribbon::RibbonPick;

    // 1. No report file: "This Protocol has no report file."
    let no_report = ran_fixture(CO2);
    std::fs::remove_file(no_report.dir.join("report.md")).expect("remove report.md");
    let mut no_report_win = Window::open(&no_report.dir);
    let no_report_msg = "This Protocol has no report file.";
    assert_eq!(
        no_report_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(no_report_msg.to_owned()))
    );
    let publish = ribbon_tab_rect(&no_report_win, RibbonPick::Stage(Stage::Publish));
    no_report_win.click(publish.center());
    let publish_cmd = ribbon_cmd_rect(&mut no_report_win, "export-report-pdf");
    no_report_win.run(vec![egui::Event::PointerMoved(publish_cmd.center())]);
    no_report_win.settle();
    assert!(
        no_report_win.drew(no_report_msg),
        "Publish tab hover must show refusal {no_report_msg:?}: {:?}",
        no_report_win.texts
    );

    // 2. Protocol not run (and no shipped .results/): "Run the Protocol before exporting its report."
    let unrun = copied_fixture(CO2);
    let mut unrun_win = Window::open(&unrun.dir);
    let not_run_msg = "Run the Protocol before exporting its report.";
    assert_eq!(
        unrun_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(not_run_msg.to_owned()))
    );
    unrun_win.select_report_in_spine("report");
    unrun_win.wait_report_settled(Duration::from_secs(90));
    let header_btn = unrun_win.text_at("Export report as PDF");
    unrun_win.run(vec![egui::Event::PointerMoved(header_btn.center())]);
    unrun_win.settle();
    assert!(
        unrun_win.drew(not_run_msg),
        "Report header button hover must show refusal {not_run_msg:?}: {:?}",
        unrun_win.texts
    );
    unrun_win.click(header_btn.center());
    assert_eq!(unrun_win.app.open_overlay(), None);

    // While a run is in progress, Export stays unavailable and Reveal file stays active.
    let run_btn = unrun_win.text_at("Run Protocol");
    unrun_win.click(run_btn.center());
    assert!(unrun_win.app.run_in_progress(), "expected active run");
    assert!(
        matches!(
            unrun_win.app.availability_of("export-report-pdf"),
            Some(Availability::Missing(_))
        ),
        "export-report-pdf must stay unavailable during an active run"
    );
    let reveal_btn = unrun_win.text_at("Reveal file");
    assert!(
        unrun_win
            .app
            .named_controls()
            .iter()
            .any(|c| c.name == "Reveal file")
            && reveal_btn.is_positive(),
        "Reveal file control should stay visible during run: {:?}",
        unrun_win.app.named_controls()
    );
    unrun_win.wait_until(Duration::from_secs(90), |w| {
        !w.app.run_in_progress() && !w.app.report_preview_loading()
    });
    assert_eq!(
        unrun_win.app.availability_of("export-report-pdf"),
        Some(Availability::Available)
    );

    // Editing a model, check, or measure SQL file after the last run marks the Protocol stale
    // and blocks export until re-run.
    let sql_path = unrun.dir.join("models/02_clean_co2_per_capita.sql");
    let orig_sql = std::fs::read_to_string(&sql_path).expect("read SQL");
    std::fs::write(&sql_path, format!("{orig_sql}\n-- stale edit\n")).expect("write stale SQL");
    unrun_win.settle();
    assert!(
        matches!(
            unrun_win.app.availability_of("export-report-pdf"),
            Some(Availability::Missing(ref s)) if s.contains("Run the Protocol")
        ),
        "stale model SQL edit must refuse export: {:?}",
        unrun_win.app.availability_of("export-report-pdf")
    );

    let stale_check = ran_fixture(CO2);
    let mut stale_check_win = Window::open(&stale_check.dir);
    assert_eq!(
        stale_check_win.app.availability_of("export-report-pdf"),
        Some(Availability::Available)
    );
    let check_path = stale_check.dir.join("checks/every_g7_below_1990.sql");
    let orig_check = std::fs::read_to_string(&check_path).expect("read check SQL");
    std::fs::write(&check_path, format!("{orig_check}\n-- stale check edit\n"))
        .expect("write stale check SQL");
    stale_check_win.settle();
    assert_eq!(
        stale_check_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(
            "Run the Protocol again before exporting its report: the Protocol changed after its last run."
                .to_string()
        )),
        "stale check SQL edit must refuse export"
    );

    let stale_measure = ran_fixture(CO2);
    let mut stale_measure_win = Window::open(&stale_measure.dir);
    assert_eq!(
        stale_measure_win.app.availability_of("export-report-pdf"),
        Some(Availability::Available)
    );
    let measure_path = stale_measure.dir.join("measures/co2_headline.sql");
    let orig_measure = std::fs::read_to_string(&measure_path).expect("read measure SQL");
    std::fs::write(
        &measure_path,
        format!("{orig_measure}\n-- stale measure edit\n"),
    )
    .expect("write stale measure SQL");
    stale_measure_win.settle();
    assert_eq!(
        stale_measure_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(
            "Run the Protocol again before exporting its report: the Protocol changed after its last run."
                .to_string()
        )),
        "stale measure SQL edit must refuse export"
    );

    // 3. Latest run failed: "Fix the failed run before exporting its report."
    let failed = ran_fixture(CO2);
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
    let mut fail_win = Window::open(&failed.dir);
    let failed_msg = "Fix the failed run before exporting its report.";
    assert_eq!(
        fail_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(failed_msg.to_owned()))
    );
    fail_win.select_report_in_spine("report");
    fail_win.wait_report_settled(Duration::from_secs(90));
    let fail_header_btn = fail_win.text_at("Export report as PDF");
    fail_win.run(vec![egui::Event::PointerMoved(fail_header_btn.center())]);
    fail_win.settle();
    assert!(
        fail_win.drew(failed_msg),
        "Report header button hover must show refusal {failed_msg:?}: {:?}",
        fail_win.texts
    );
}

#[test]
fn export_report_pdf_with_failed_guard_prompts_confirmation_before_writing() {
    use brightfield_keys::ribbon::Stage;
    use brightfield_keys::Availability;
    use brightfield_shell::ribbon::RibbonPick;

    // 1. Clean green run exports asynchronously off the UI thread with no confirmation modal,
    // keeping frames painting while the background worker resolves charts and compiles Typst.
    let clean = ran_fixture(CO2);
    let clean_out = tempfile::Builder::new()
        .prefix("bf-report-clean-pdf-")
        .tempdir()
        .expect("clean exports tempdir");
    let mut clean_win = Window::open_exporting(&clean.dir, clean_out.path());
    assert_eq!(
        clean_win.app.availability_of("export-report-pdf"),
        Some(Availability::Available)
    );
    let clean_publish = ribbon_tab_rect(&clean_win, RibbonPick::Stage(Stage::Publish));
    clean_win.click(clean_publish.center());
    let clean_publish_cmd = ribbon_cmd_rect(&mut clean_win, "export-report-pdf");
    clean_win.click_now(clean_publish_cmd.center());
    assert!(
        clean_win.app.report_export_in_progress(),
        "clean PDF export must run on background worker rather than blocking the click frame"
    );
    clean_win.run(Vec::new());
    assert!(
        clean_win.drew("Exporting report as PDF..."),
        "calm status cue must appear while exporting in the background: {:?}",
        clean_win.texts
    );
    assert_eq!(
        clean_win.app.availability_of("export-report-pdf"),
        Some(Availability::Missing(
            "Wait for the report PDF export to finish.".to_string()
        ))
    );
    let frames_painted = clean_win.wait_report_export_settled(Duration::from_secs(90));
    assert!(
        frames_painted >= 1,
        "UI frames must keep painting while background PDF export runs"
    );
    assert_eq!(
        clean_win.app.open_overlay(),
        None,
        "clean report without failed guards must export directly without confirmation"
    );
    let clean_pdf_path = clean_out.path().join("report.pdf");
    let clean_pdf = std::fs::read(&clean_pdf_path).expect("clean report.pdf written");
    assert!(clean_pdf.starts_with(b"%PDF"));
    assert!(!pdf_text(&clean_pdf).contains("Premise failed"));

    // Custom `manifest.report` path (e.g. `reports/q1.md`) uses its filename stem (`q1.pdf`).
    let custom = ran_fixture(CO2);
    std::fs::create_dir_all(custom.dir.join("reports")).expect("reports dir");
    std::fs::rename(
        custom.dir.join("report.md"),
        custom.dir.join("reports/q1.md"),
    )
    .expect("move report to reports/q1.md");
    let manifest_text = std::fs::read_to_string(custom.dir.join("arcform.yaml")).expect("manifest");
    std::fs::write(
        custom.dir.join("arcform.yaml"),
        format!("report: reports/q1.md\n{manifest_text}"),
    )
    .expect("set custom manifest.report");
    let custom_rerun = run_protocol(&custom.dir);
    assert!(custom_rerun.succeeded);
    let custom_out = tempfile::Builder::new()
        .prefix("bf-report-custom-stem-pdf-")
        .tempdir()
        .expect("custom exports tempdir");
    let mut custom_win = Window::open_exporting(&custom.dir, custom_out.path());
    let custom_publish = ribbon_tab_rect(&custom_win, RibbonPick::Stage(Stage::Publish));
    custom_win.click(custom_publish.center());
    let custom_cmd = ribbon_cmd_rect(&mut custom_win, "export-report-pdf");
    custom_win.click(custom_cmd.center());
    custom_win.wait_report_export_settled(Duration::from_secs(90));
    let q1_pdf = std::fs::read(custom_out.path().join("q1.pdf"))
        .expect("custom report: reports/q1.md must export as q1.pdf");
    assert!(q1_pdf.starts_with(b"%PDF"));
    assert!(!custom_out.path().join("report.pdf").exists());

    // 2. Failed severity:warn guard prompts confirmation naming the check and risk line.
    let ran = ran_fixture(CO2);
    mutate_co2_per_capita(&ran.dir, &[("JPN", "2024", "12.500")]);
    let rerun = run_protocol(&ran.dir);
    assert!(rerun.succeeded);

    let guarded_out = tempfile::Builder::new()
        .prefix("bf-report-guarded-pdf-")
        .tempdir()
        .expect("guarded exports tempdir");
    let guarded_pdf_path = guarded_out.path().join("report.pdf");

    let mut win = Window::open_exporting(&ran.dir, guarded_out.path());
    win.select_report_in_spine("report");
    win.wait_report_settled(Duration::from_secs(90));

    // Clicking Report header button runs prepare in background, opens confirmation modal, and writes nothing yet.
    let header_btn = win.text_at("Export report as PDF");
    win.click(header_btn.center());
    win.wait_report_export_settled(Duration::from_secs(90));
    assert_eq!(
        win.app.open_overlay(),
        Some("export-report-confirm"),
        "failed guard must open confirmation modal before exporting"
    );
    assert!(
        !guarded_pdf_path.exists(),
        "PDF must not be written before confirmation"
    );
    assert!(
        win.drew("every_g7_below_1990"),
        "confirmation modal must name failed check: {:?}",
        win.texts
    );
    assert!(
        win.drew("1 row"),
        "confirmation modal must include row count: {:?}",
        win.texts
    );
    assert!(
        win.drew("risk: The report claims every G7 country emits less CO2 per person than it did in 1990"),
        "confirmation modal must show risk line: {:?}",
        win.texts
    );

    // Cancelling dismisses the modal and writes nothing.
    let cancel_btn = win.text_at("Cancel");
    win.click(cancel_btn.center());
    assert_eq!(win.app.open_overlay(), None);
    assert!(!guarded_pdf_path.exists());

    // Invoking via Publish tab opens the same confirmation modal; Esc also cancels cleanly.
    let publish = ribbon_tab_rect(&win, RibbonPick::Stage(Stage::Publish));
    win.click(publish.center());
    let publish_cmd = ribbon_cmd_rect(&mut win, "export-report-pdf");
    win.click(publish_cmd.center());
    win.wait_report_export_settled(Duration::from_secs(90));
    assert_eq!(win.app.open_overlay(), Some("export-report-confirm"));
    win.key(egui::Key::Escape);
    assert_eq!(win.app.open_overlay(), None);
    assert!(!guarded_pdf_path.exists());

    // Confirming with Export flagged PDF runs write job in background and writes the flagged PDF.
    let toasts_before = win.app.toasts().len();
    let publish = ribbon_tab_rect(&win, RibbonPick::Stage(Stage::Publish));
    win.click(publish.center());
    let publish_cmd = ribbon_cmd_rect(&mut win, "export-report-pdf");
    win.click(publish_cmd.center());
    win.wait_report_export_settled(Duration::from_secs(90));
    assert_eq!(win.app.open_overlay(), Some("export-report-confirm"));
    let confirm_btn = win.text_at("Export flagged PDF");
    win.click(confirm_btn.center());
    win.wait_report_export_settled(Duration::from_secs(90));
    assert_eq!(win.app.open_overlay(), None);

    let flagged_pdf = std::fs::read(&guarded_pdf_path).expect("flagged report.pdf written");
    assert!(flagged_pdf.starts_with(b"%PDF"));
    let text = pdf_text(&flagged_pdf);
    assert!(text.contains("Premise failed"), "{text}");
    assert!(text.contains("every_g7_below_1990"), "{text}");
    assert!(
        win.app.toasts().len() > toasts_before || win.drew("Exported report.pdf"),
        "expected calm export toast: {:?}",
        win.texts
    );

    // Switching documents while the confirmation modal is open clears the overlay.
    let publish = ribbon_tab_rect(&win, RibbonPick::Stage(Stage::Publish));
    win.click(publish.center());
    let publish_cmd = ribbon_cmd_rect(&mut win, "export-report-pdf");
    win.click(publish_cmd.center());
    win.wait_report_export_settled(Duration::from_secs(90));
    assert_eq!(win.app.open_overlay(), Some("export-report-confirm"));
    win.app
        .open_queue()
        .push(OpenRequest::Path(clean.dir.join("arcform.yaml")));
    win.wait_until(Duration::from_secs(90), |w| w.app.open_overlay().is_none());

    // Switching documents while an export job is in flight cancels it so a stale confirmation
    // never lands onto the newly opened Protocol.
    let swap_out = tempfile::Builder::new()
        .prefix("bf-report-swap-pdf-")
        .tempdir()
        .expect("swap exports tempdir");
    let mut swap_win = Window::open_exporting(&ran.dir, swap_out.path());
    let swap_publish = ribbon_tab_rect(&swap_win, RibbonPick::Stage(Stage::Publish));
    swap_win.click(swap_publish.center());
    let swap_cmd = ribbon_cmd_rect(&mut swap_win, "export-report-pdf");
    swap_win.click_now(swap_cmd.center());
    assert!(swap_win.app.report_export_in_progress());
    swap_win
        .app
        .open_queue()
        .push(OpenRequest::Path(clean.dir.join("arcform.yaml")));
    swap_win.wait_until(Duration::from_secs(90), |w| {
        w.app
            .held_protocol_dir()
            .as_deref()
            .is_some_and(|p| p == clean.dir.as_path())
            && !w.app.report_export_in_progress()
    });
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(50));
        swap_win.settle();
    }
    assert_eq!(
        swap_win.app.open_overlay(),
        None,
        "stale export completion must never open confirmation modal after document swap"
    );
    assert!(!swap_out.path().join("report.pdf").exists());

    // 3. Confined restricted Protocol with shipped `.results/` exports PDF without touching `.duckdb`.
    let shipped = ran_fixture(CO2);
    let results_dir = shipped.dir.join(".results");
    std::fs::create_dir_all(&results_dir).expect(".results dir");
    let summary = arc::spec::run_summary(&shipped.dir).expect("run summary builds");
    std::fs::write(
        results_dir.join("run-summary.json"),
        serde_json::to_string_pretty(&summary).expect("serialises run summary"),
    )
    .expect("writes run-summary.json");
    let db = arc::spec::protocol_db_path(&shipped.dir).expect("db path");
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
    std::fs::write(&db, b"corrupt database bytes never opened in confined mode")
        .expect("poisons db");

    let confined_out = tempfile::Builder::new()
        .prefix("bf-report-confined-pdf-")
        .tempdir()
        .expect("confined exports tempdir");
    let history = isolated_app_dirs().join("history");
    let mut restricted_win = Window {
        app: MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
            .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell"))))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(history)))
            .exporting_files_to(confined_out.path().to_path_buf()),
        ctx: egui::Context::default(),
        screen: egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(DEFAULT_WINDOW.0, DEFAULT_WINDOW.1),
        ),
        texts: Vec::new(),
        text_rects: Vec::new(),
    };
    restricted_win.settle();
    restricted_win
        .app
        .open_queue()
        .push(OpenRequest::Path(shipped.dir.join("arcform.yaml")));
    restricted_win.wait_until(Duration::from_secs(90), |w| w.app.restricted().is_some());
    restricted_win.settle();
    assert_eq!(
        restricted_win.app.availability_of("export-report-pdf"),
        Some(Availability::Available)
    );
    let publish = ribbon_tab_rect(&restricted_win, RibbonPick::Stage(Stage::Publish));
    restricted_win.click(publish.center());
    let publish_cmd = ribbon_cmd_rect(&mut restricted_win, "export-report-pdf");
    restricted_win.click(publish_cmd.center());
    restricted_win.wait_report_export_settled(Duration::from_secs(90));
    let confined_pdf = std::fs::read(confined_out.path().join("report.pdf"))
        .expect("confined report.pdf must export without reading poisoned .duckdb");
    assert!(confined_pdf.starts_with(b"%PDF"));
}

#[test]
fn opening_shared_zip_before_trust_previews_bound_report_without_duckdb() {
    agent_protocol::arc_stores();
    let tmp = tempfile::Builder::new()
        .prefix("bf-share-preview-report-")
        .tempdir()
        .expect("tempdir");
    let src = tmp.path().join("src/shared_brief");
    std::fs::create_dir_all(src.join("data")).expect("data dir");
    std::fs::create_dir_all(src.join("models")).expect("models dir");
    std::fs::create_dir_all(src.join("measures")).expect("measures dir");
    std::fs::create_dir_all(src.join("checks")).expect("checks dir");
    std::fs::create_dir_all(src.join("charts")).expect("charts dir");
    std::fs::create_dir_all(src.join("dashboards")).expect("dashboards dir");
    std::fs::create_dir_all(src.join("reports")).expect("reports dir");

    std::fs::write(
        src.join("data/orders.csv"),
        "region,amount\nNorth,120.5\nSouth,-10.0\n",
    )
    .expect("csv");
    std::fs::write(
        src.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv('data/orders.csv');\n",
    )
    .expect("orders sql");
    std::fs::write(
        src.join("models/02_report_summary.sql"),
        "CREATE OR REPLACE TABLE report_summary AS SELECT 'North' AS top_region, 2::BIGINT AS order_count FROM orders;\n",
    )
    .expect("summary sql");
    std::fs::write(
        src.join("measures/kpis.sql"),
        "SELECT sum(amount)::DOUBLE AS total_amount FROM orders;\n",
    )
    .expect("measure sql");
    std::fs::write(
        src.join("checks/positive_amounts.sql"),
        "SELECT region, amount FROM orders WHERE amount < 0;\n",
    )
    .expect("check sql");
    std::fs::write(
        src.join("charts/orders_bar.yaml"),
        "\
title: Orders by region
plot:
  - mark: barY
    data: { from: orders }
    x: region
    y: amount
",
    )
    .expect("chart");
    std::fs::write(
        src.join("dashboards/overview.yaml"),
        "\
title: Overview Dashboard
hconcat:
  - chart: orders_bar
",
    )
    .expect("dashboard");
    std::fs::write(
        src.join("reports/brief.md"),
        "\
---
title: Shared Sales Brief
subtitle: Pre-Trust Check
---

Total across regions: {{ measures.kpis.total_amount | .1f }} with leader {{ tables.report_summary[0].top_region }}.

{{ table(\"report_summary\") }}

<!-- guard: positive_amounts -->
All order amounts were positive.
<!-- /guard -->

![Orders chart](charts/orders_bar.yaml)

![](dashboards/overview.yaml)
",
    )
    .expect("report");
    std::fs::write(
        src.join("arcform.yaml"),
        "\
name: shared_brief
engine: duckdb
report: reports/brief.md
steps:
  - name: orders
    sql: models/01_orders.sql
  - name: report_summary
    sql: models/02_report_summary.sql
  - name: kpis
    measure: measures/kpis.sql
  - name: positive_amounts
    check: checks/positive_amounts.sql
    severity: warn
    risk: Negative order total recorded
",
    )
    .expect("manifest");

    run_protocol(&src);

    let zip_path = tmp.path().join("shared_brief.zip");
    brightfield_shell::share_protocol::write_archive(&src, &zip_path)
        .expect("write_archive succeeds");

    let unpacked_root = tmp.path().join("unpacked_protocols");
    let extracted = brightfield_shell::protocol_archive::unpack(&zip_path, &unpacked_root)
        .expect("archive unpacks cleanly");

    // Confirm no `.duckdb` file exists in the extracted Protocol or arc's DB store for it, and
    // zero local runs exist before or after preview.
    assert!(
        arc::spec::protocol_db_path(&extracted).is_ok_and(|p| !p.exists()),
        "extracted archive must have no .duckdb database"
    );
    let runs_dir = run::runs_dir(&extracted);
    assert_eq!(
        std::fs::read_dir(&runs_dir).map_or(0, Iterator::count),
        0,
        "extracted archive must have no local run records"
    );

    // 1. Confined `prepare_report` resolves values, inline charts, guard status, and provenance
    //    without touching DuckDB or running SQL.
    let mut prepared = brightfield_shell::export::prepare_report(&extracted, true)
        .expect("confined prepare_report succeeds over shared archive");
    assert_eq!(prepared.failed_guards.len(), 1);
    assert_eq!(prepared.failed_guards[0].name, "positive_amounts");
    assert_eq!(prepared.failed_guards[0].rows_returned, Some(1));
    assert_eq!(prepared.input_owned.charts.len(), 2);
    assert!(prepared
        .input_owned
        .charts
        .iter()
        .all(|c| !c.png.is_empty()));
    assert!(prepared.input_owned.provenance.is_some());

    let pdf_bytes = brightfield_report::compile_pdf(&prepared.input())
        .expect("Typst compiles confined shared report");
    let rendered = pdf_text(&pdf_bytes);
    for expected in [
        "Shared Sales Brief",
        "Pre-Trust Check",
        "Total across regions: 110.5 with leader North.",
        "Premise failed",
        "positive_amounts",
        "Negative order total recorded",
        "Orders chart",
        "Overview Dashboard",
        "How this was derived",
    ] {
        assert!(
            rendered.contains(expected),
            "expected {expected:?} in compiled confined PDF:\n{rendered}"
        );
    }

    // Remove temporary `prepared` borrow before opening the same extracted folder in the window.
    prepared.input_owned.charts.clear();

    // 2. Open the extracted `.zip` folder untrusted in Brightfield and view `CanvasHolds::Report`.
    let mut win = Window::empty();
    win.app
        .open_queue()
        .push(OpenRequest::Path(extracted.join("arcform.yaml")));
    win.wait_until(Duration::from_secs(90), |w| w.app.restricted().is_some());
    win.settle();

    win.select_report_in_spine("Shared Sales Brief");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Report {
            node: report_node_id("shared_brief", "brief"),
        }
    );
    win.wait_report_settled(Duration::from_secs(90));

    let page_count = win.app.report_page_count();
    assert!(
        page_count >= 1,
        "untrusted shared archive must render report preview pages"
    );
    assert!(
        win.drew(&format!("Page 1 of {page_count}")),
        "expected page counter in {:?}",
        win.texts
    );
    assert!(
        win.drew("positive_amounts"),
        "expected failed guard name in preview banner: {:?}",
        win.texts
    );
    assert!(
        win.drew("Negative order total recorded"),
        "expected failed guard risk line in preview banner: {:?}",
        win.texts
    );
    assert!(
        win.app.report_chart_cache_stats().1 >= 2,
        "both inline chart and dashboard must capture from shipped .results/ Parquet"
    );
    assert_eq!(
        std::fs::read_dir(&runs_dir).map_or(0, Iterator::count),
        0,
        "opening shared zip before Trust must execute zero SQL runs"
    );
    assert!(
        arc::spec::protocol_db_path(&extracted).is_ok_and(|p| !p.exists()),
        "opening shared zip before Trust must create no .duckdb database"
    );
}
