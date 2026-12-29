//! End-to-end window tests for the console's Tests view:
//! - lists tests declared in `tests.yaml` with their risk lines
//! - runs `arc test` from the window (palette verb and Tests pane button)
//! - shows passed and failed tests with each test's risk and what happened
//! - opens `tests.yaml` in the console's Editor tab, saves edits, and refreshes
//! - refuses to run tests on an untrusted Protocol

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::protocol_tests::TestOutcome;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};
use brightfield_workbench::arrangement::LEDGER_RAIL;

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, open_console_tab, press, runner, ConsoleTab};

const TEST_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-proto-tests-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch root");
        root
    })
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[must_use = "the environment isolation guard must live for the whole test"]
fn isolate(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    let held = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = scratch().join(test);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("config")).expect("config dir");
    std::fs::create_dir_all(root.join("protocols")).expect("protocols dir");
    std::fs::create_dir_all(root.join("history")).expect("history dir");
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::remove_var(OFFLINE_VAR);
    (held, root)
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    last_text: Vec<(egui::Pos2, String)>,
}

impl Window {
    fn over(boot: Boot, history: &Path, runner: Runner) -> Self {
        use_own_preview_gate_on_this_thread();
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
        };
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.time += 1.0;
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut texts);
        }
        self.last_text = texts;
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.run(Vec::new());
        }
    }

    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.last_text
            .iter()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn has_text_containing(&self, needle: &str) -> bool {
        self.last_text.iter().any(|(_, text)| text.contains(needle))
    }

    fn click(&mut self, at: egui::Pos2) {
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![egui::Event::PointerMoved(at), btn(true), btn(false)]);
        self.settle();
    }

    fn wait_for_tests(&mut self) {
        let start = Instant::now();
        while self.app.tests_in_progress() {
            assert!(
                start.elapsed() < TEST_PATIENCE,
                "timed out waiting for arc test"
            );
            std::thread::sleep(Duration::from_millis(30));
            self.run(Vec::new());
        }
        self.settle();
    }
}

fn write_test_protocol(folder: &Path) {
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::create_dir_all(folder.join("data")).expect("data dir");
    std::fs::write(
        folder.join("data/orders.csv"),
        "id,amount\n1,10\n2,25\n3,-5\n",
    )
    .expect("orders.csv");
    std::fs::write(
        folder.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
    )
    .expect("01_orders.sql");
    std::fs::write(
        folder.join(arc::spec::MANIFEST_FILENAME),
        "name: tested_orders\nengine: duckdb\nsteps:\n  - name: load_orders\n    sql: models/01_orders.sql\n",
    )
    .expect("arcform.yaml");
    std::fs::write(
        folder.join("tests.yaml"),
        r#"- name: row_count_present
  risk: Published orders table ships empty
  checks:
    - SELECT 1 WHERE (SELECT count(*) FROM orders) = 0

- name: no_negative_amounts
  risk: Refunds slip into revenue totals as negative amounts
  checks:
    - SELECT id, amount FROM orders WHERE amount < 0
"#,
    )
    .expect("tests.yaml");
}

#[test]
fn tests_view_runs_arc_test_lists_pass_and_fail_and_edits_tests_yaml_in_editor() {
    let (_held, root) = isolate("tests_view_e2e");
    let folder = root.join("tested_orders");
    write_test_protocol(&folder);

    trust::Store::current()
        .trust(&folder)
        .expect("trust folder");

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &folder.to_string_lossy());
    win.settle();

    // Open the console on the Tests tab and verify both declared tests and their risks show before running.
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Tests")
    );
    assert!(win.has_text_containing("row_count_present"));
    assert!(win.has_text_containing("Published orders table ships empty"));
    assert!(win.has_text_containing("no_negative_amounts"));
    assert!(win.has_text_containing("Refunds slip into revenue totals as negative amounts"));

    // Click "Run tests" in the Tests pane.
    let run_btn = win
        .text_pos("Run tests")
        .expect("Run tests button drawn in Tests pane");
    win.click(run_btn);
    win.wait_for_tests();

    // Verify structured state: 1 passed, 1 failed, both with risks and the failure with what happened.
    assert_eq!(win.app.protocol_tests().counts(), (1, 1, 0));
    let rows = win.app.protocol_tests().rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name, "row_count_present");
    assert_eq!(rows[0].outcome, TestOutcome::Passed);
    assert_eq!(rows[0].risk, "Published orders table ships empty");

    assert_eq!(rows[1].name, "no_negative_amounts");
    assert_eq!(
        rows[1].risk,
        "Refunds slip into revenue totals as negative amounts"
    );
    match &rows[1].outcome {
        TestOutcome::Failed { what } => {
            assert!(
                what.contains("returned 1 rows") && what.contains("-5"),
                "failure detail must report what happened: {what}"
            );
        }
        other => panic!("expected Failed outcome, got {other:?}"),
    }

    // Verify rendered text shows Passed, Failed, risk lines, and what happened.
    assert!(win.has_text_containing("Passed"));
    assert!(win.has_text_containing("Failed"));
    assert!(win.has_text_containing("1 passed, 1 failed"));
    assert!(win.has_text_containing("returned 1 rows"));

    // Click "Edit tests.yaml" and verify tests.yaml opens editable in the Editor tab.
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn in Tests pane");
    win.click(edit_btn);
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml")
    );
    let drawn = win
        .app
        .chart_doc()
        .editor_drawn()
        .expect("Editor tab drew tests.yaml");
    assert!(!drawn.read_only, "tests.yaml must open editable");
    assert_eq!(drawn.title, "tests.yaml");
    assert!(drawn.text.contains("no_negative_amounts"));

    // Update tests.yaml so both tests pass, save, and re-run through the palette (`run-protocol-tests`).
    std::fs::write(
        folder.join("tests.yaml"),
        r#"- name: row_count_present
  risk: Published orders table ships empty
  checks:
    - SELECT 1 WHERE (SELECT count(*) FROM orders) = 0

- name: positive_ids
  risk: Missing or zero order identifiers
  checks:
    - SELECT id FROM orders WHERE id <= 0
"#,
    )
    .expect("update tests.yaml");
    win.settle();

    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Run tests".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_tests();

    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Tests")
    );
    assert_eq!(win.app.protocol_tests().counts(), (2, 0, 0));
    assert!(win.has_text_containing("2 tests passed"));
    assert!(win.has_text_containing("Missing or zero order identifiers"));
}

#[test]
fn tests_view_refuses_to_run_on_an_untrusted_protocol() {
    let (_held, root) = isolate("tests_view_untrusted");
    let folder = root.join("untrusted_orders");
    write_test_protocol(&folder);
    // Deliberately do NOT trust `folder`.

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &folder.to_string_lossy());
    win.settle();

    let availability = win.app.availability_of("run-protocol-tests");
    assert!(
        matches!(
            availability,
            Some(brightfield_keys::Availability::Missing(ref msg)) if msg.contains("trusted Protocol")
        ),
        "untrusted Protocol must refuse run-protocol-tests: {availability:?}"
    );
    assert!(
        !win.app.run_protocol_tests(None, &ctx),
        "run_protocol_tests must refuse on an untrusted Protocol"
    );
    assert!(!win.app.tests_in_progress());
}
