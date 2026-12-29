//! End-to-end window tests for the console's Tests view:
//! - lists tests declared in `tests.yaml` with their risk lines
//! - runs `arc test` from the window (palette verb and Tests pane button)
//! - shows passed and failed tests with each test's risk and what happened
//! - edits `tests.yaml` directly in the console's Editor tab, saves before running
//!   or via Cmd+S, and invalidates cached results for edited tests
//! - preserves unsaved chart edits in Versions when opening `tests.yaml`, allows
//!   returning to the chart or step SQL, and drops `tests.yaml` on document swap
//! - settles dirty step SQL in the step pane before running `arc test`
//! - refuses to run tests on an untrusted Protocol

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::protocol_tests::TestOutcome;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};
use brightfield_workbench::arrangement::LEDGER_RAIL;
use brightfield_workbench::PaneKey;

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

    fn focus_editor_surface(&mut self) {
        assert!(
            self.app
                .focus_pane(PaneKey::new(brightfield_shell::editor::EDITOR)),
            "the editor pane is in the window"
        );
        self.settle();
        let rail = self
            .app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew open");
        let body_top = rail.top() + brightfield_workbench::chrome::rail_selector_height();
        // Past the gutter line numbers and below any optional Back bar.
        self.click(egui::pos2(rail.left() + 150.0, body_top + 48.0));
        assert!(
            self.ctx.memory(|m| m.focused()).is_some(),
            "clicking into the editor surface must focus its text buffer"
        );
    }

    fn replace_editor_text(&mut self, new_text: &str) {
        self.focus_editor_surface();
        self.run(vec![press(egui::Key::A, egui::Modifiers::COMMAND)]);
        self.run(vec![egui::Event::Text(new_text.to_string())]);
        self.settle();
    }

    fn leave_text_focus(&mut self) {
        self.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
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

    // Edit tests.yaml directly in the Editor buffer WITHOUT saving first, then run
    // `run-protocol-tests` through the palette so `run_protocol_tests` must save the
    // dirty buffer to disk before spawning `arc test`.
    let updated_yaml = r#"- name: row_count_present
  risk: Published orders table ships empty
  checks:
    - SELECT 1 WHERE (SELECT count(*) FROM orders) = 0

- name: positive_ids
  risk: Missing or zero order identifiers
  checks:
    - SELECT id FROM orders WHERE id <= 0
"#;
    win.replace_editor_text(updated_yaml);
    assert!(
        win.app.chart_doc().editor_buffer().is_some(),
        "editing tests.yaml in the Editor tab must mark the buffer dirty"
    );
    win.leave_text_focus();

    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Run tests".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_tests();

    let on_disk = std::fs::read_to_string(folder.join("tests.yaml")).expect("read tests.yaml");
    assert!(
        on_disk.contains("positive_ids"),
        "running tests must save the dirty tests.yaml buffer to disk: {on_disk}"
    );
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Tests")
    );
    assert_eq!(win.app.protocol_tests().counts(), (2, 0, 0));
    assert!(win.has_text_containing("2 tests passed"));
    assert!(win.has_text_containing("Missing or zero order identifiers"));

    // Now edit `positive_ids`'s check in the Editor and save with Cmd+S:
    // the edited test's cached result must invalidate back to NotRun while the
    // untouched test keeps its Passed outcome.
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn in Tests pane");
    win.click(edit_btn);
    let edited_check_yaml = r#"- name: row_count_present
  risk: Published orders table ships empty
  checks:
    - SELECT 1 WHERE (SELECT count(*) FROM orders) = 0

- name: positive_ids
  risk: Missing or zero order identifiers
  checks:
    - SELECT id FROM orders WHERE id < 10
"#;
    win.replace_editor_text(edited_check_yaml);
    win.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
    win.settle();

    let saved_on_disk =
        std::fs::read_to_string(folder.join("tests.yaml")).expect("read saved tests.yaml");
    assert!(
        saved_on_disk.contains("id < 10"),
        "Cmd+S in the Editor must write tests.yaml: {saved_on_disk}"
    );
    assert!(
        win.app.chart_doc().editor_buffer().is_none(),
        "Cmd+S must clear the dirty editor buffer"
    );

    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let after_edit = win.app.protocol_tests().rows();
    assert_eq!(after_edit.len(), 2);
    assert_eq!(after_edit[0].name, "row_count_present");
    assert_eq!(after_edit[0].outcome, TestOutcome::Passed);
    assert_eq!(after_edit[1].name, "positive_ids");
    assert_eq!(after_edit[1].outcome, TestOutcome::NotRun);
}

#[test]
fn edit_tests_yaml_preserves_unsaved_chart_edits_returns_to_chart_and_clears_on_swap() {
    let (_held, root) = isolate("tests_view_editor_lifecycle");
    let input_dir = root.join("input");
    std::fs::create_dir_all(&input_dir).expect("input dir");
    let csv = input_dir.join("orders_chart.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,25\n3,40\n").expect("orders_chart.csv");

    let history_dir = root.join("history");
    let mut win = Window::over(Boot::empty(), &history_dir, runner());
    win.app.open_queue().push(OpenRequest::Path(csv));
    win.settle();

    let proto_a = win
        .app
        .own_protocol()
        .expect("opening CSV created a Protocol")
        .dir
        .clone();
    std::fs::write(
        proto_a.join("tests.yaml"),
        "- name: smoke\n  risk: Empty table\n  checks:\n    - SELECT 1 WHERE false\n",
    )
    .expect("write tests.yaml");
    win.settle();

    let chart_file = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("chart spec path");
    let chart_title = chart_file
        .file_name()
        .expect("chart filename")
        .to_string_lossy()
        .into_owned();

    // Edit the chart YAML in the Editor tab WITHOUT saving.
    open_console_tab(&mut win, ConsoleTab::Editor, |w| &w.app, |w, e| w.run(e));
    win.focus_editor_surface();
    win.run(vec![press(egui::Key::Home, egui::Modifiers::NONE)]);
    win.run(vec![egui::Event::Text(
        "# unsaved chart note before tests\n".to_string(),
    )]);
    win.settle();
    assert!(
        win.app.chart_doc().editor_buffer().is_some(),
        "chart YAML buffer must be dirty before clicking Edit tests.yaml"
    );

    // Switch to Tests and click Edit tests.yaml: the unsaved chart edits must be kept
    // in Versions rather than silently discarded.
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn");
    win.click(edit_btn);

    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml")
    );
    let history = brightfield_protocol::chart_history::LocalHistory::at_root(&history_dir);
    let versions: Vec<String> = history
        .entries_for_file(&chart_file)
        .expect("list chart versions")
        .into_iter()
        .map(|entry| {
            history
                .read_for_file(&chart_file, &entry.id)
                .expect("read version")
        })
        .collect();
    assert!(
        versions
            .iter()
            .any(|text| text.contains("# unsaved chart note before tests")),
        "unsaved chart YAML must be preserved in Versions when opening tests.yaml; got {versions:?}"
    );

    // Click "Back to chart" in the Editor tab and verify the chart YAML returns.
    let back_btn = win
        .text_pos("Back to chart")
        .expect("Back to chart button drawn above tests.yaml");
    win.click(back_btn);
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some(chart_title.as_str())
    );
    let drawn_chart = win
        .app
        .chart_doc()
        .editor_drawn()
        .expect("chart YAML redrawn after Back to chart");
    assert_eq!(drawn_chart.title, chart_title);

    // Re-open tests.yaml, switch back to Tests so Editor is NOT drawn on the swap,
    // then swap to a chartless Protocol B: Protocol A's tests.yaml must be dropped
    // immediately so the 4th tab strip reads "Editor" even before clicking Editor.
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn");
    win.click(edit_btn);
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml")
    );
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));

    let proto_b = root.join("chartless_b");
    write_test_protocol(&proto_b);
    trust::Store::current()
        .trust(&proto_b)
        .expect("trust proto_b");
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &proto_b.to_string_lossy());
    win.settle();
    // Reopen the console on Tests (not Editor) because one-step Protocols open collapsed,
    // and assert the 4th tab strip reads "Editor" rather than Protocol A's "tests.yaml"
    // before the Editor tab is ever clicked or drawn.
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let editor_tab_rect = win
        .app
        .rail_name_rect(LEDGER_RAIL, 3)
        .expect("console strip draws Editor tab at index 3");
    assert!(
        !win.last_text
            .iter()
            .any(|(pos, text)| editor_tab_rect.contains(*pos) && text == "tests.yaml"),
        "swapping to Protocol B while Tests is in front must drop Protocol A's tests.yaml from the Editor tab immediately"
    );
    open_console_tab(&mut win, ConsoleTab::Editor, |w| &w.app, |w, e| w.run(e));
    assert_ne!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml"),
        "swapping to a chartless Protocol B must not keep Protocol A's tests.yaml open"
    );
}

#[test]
fn run_protocol_tests_saves_dirty_step_sql_before_running() {
    let (_held, root) = isolate("tests_view_dirty_step_sql");
    let folder = root.join("dirty_step_orders");
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::create_dir_all(folder.join("data")).expect("data dir");
    std::fs::write(folder.join("data/orders.csv"), "id,amount\n1,10\n2,25\n").expect("orders.csv");
    std::fs::write(
        folder.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
    )
    .expect("01_orders.sql");
    std::fs::write(
        folder.join(arc::spec::MANIFEST_FILENAME),
        "name: dirty_step_orders\nengine: duckdb\nsteps:\n  - name: load_orders\n    sql: models/01_orders.sql\n",
    )
    .expect("arcform.yaml");
    std::fs::write(
        folder.join("tests.yaml"),
        "- name: no_negative_amounts\n  risk: Negative amounts break revenue\n  checks:\n    - SELECT id, amount FROM orders WHERE amount < 0\n",
    )
    .expect("tests.yaml");

    trust::Store::current()
        .trust(&folder)
        .expect("trust folder");

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &folder.to_string_lossy());
    win.settle();

    // First run passes on clean SQL.
    assert!(win.app.run_protocol_tests(None, &ctx));
    win.wait_for_tests();
    assert_eq!(win.app.protocol_tests().counts(), (1, 0, 0));

    // Break `load_orders` SQL in the step pane WITHOUT saving, then run tests:
    // `run_protocol_tests` must save the dirty step SQL first so `arc test`
    // catches the regression instead of reporting a stale pass.
    let broken_sql = "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, -99 AS amount;\n";
    win.app.set_step_sql_text(&ctx, "load_orders", broken_sql);
    win.settle();
    assert!(
        win.app.run_protocol_tests(None, &ctx),
        "run_protocol_tests should save dirty step SQL and start arc test"
    );
    win.wait_for_tests();

    let sql_on_disk =
        std::fs::read_to_string(folder.join("models/01_orders.sql")).expect("read 01_orders.sql");
    assert_eq!(sql_on_disk, broken_sql);
    assert_eq!(win.app.protocol_tests().counts(), (0, 1, 0));
    match &win.app.protocol_tests().rows()[0].outcome {
        TestOutcome::Failed { what } => {
            assert!(
                what.contains("-99"),
                "failure output should reflect the unsaved step SQL edit: {what}"
            );
        }
        other => panic!("expected Failed outcome after breaking step SQL, got {other:?}"),
    }

    // Also verify a refused `run_protocol_tests` (e.g. a dirty step SQL conflict)
    // does NOT mark the Protocol's own last run as failed.
    assert!(win.app.run_protocol(&ctx));
    let start = Instant::now();
    while win.app.run_in_progress() {
        assert!(start.elapsed() < TEST_PATIENCE, "timed out waiting for run");
        std::thread::sleep(Duration::from_millis(30));
        win.run(Vec::new());
    }
    win.settle();
    let run_before = win.app.last_run();
    assert!(
        run_before
            .as_ref()
            .is_some_and(|r| r.state == brightfield_workbench::RunState::Fresh),
        "expected Fresh run before conflict check, got {run_before:?}"
    );
    // Open step SQL, edit in memory, then modify on disk to arm a save conflict.
    win.app.set_step_sql_text(
        &ctx,
        "load_orders",
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, 50 AS amount;\n",
    );
    win.settle();
    std::fs::write(
        folder.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT 1 AS id, 77 AS amount;\n",
    )
    .expect("external edit to 01_orders.sql");
    assert!(
        !win.app.run_protocol_tests(None, &ctx),
        "conflicted step SQL must refuse run_protocol_tests"
    );
    assert_eq!(
        win.app.last_run(),
        run_before,
        "a refused run_protocol_tests must not mark the Protocol's last_run as failed"
    );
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

#[test]
fn dirty_tests_yaml_survives_model_to_grid_table_switches() {
    use brightfield_render::model_scene::Selection;

    let (_held, root) = isolate("tests_view_model_grid_switch");
    let input = root.join("input");
    std::fs::create_dir_all(&input).expect("input dir");
    let a = input.join("customers.csv");
    let b = input.join("orders.csv");
    std::fs::write(&a, "customer_id,name\n1,Ada\n2,Lin\n").expect("customers.csv");
    std::fs::write(&b, "order_id,customer_id,amount\n10,1,42\n11,2,19\n").expect("orders.csv");

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    win.app
        .open_queue()
        .push(OpenRequest::AddSources(vec![a, b]));
    win.settle();
    assert!(
        win.app.model_pane().is_some(),
        "two-source Protocol should open onto the Model view"
    );

    let dir = win
        .app
        .held_protocol_dir()
        .expect("model Protocol has a folder");
    std::fs::write(
        dir.join("tests.yaml"),
        "- name: smoke\n  risk: Empty customers\n  checks:\n    - SELECT 1 WHERE false\n",
    )
    .expect("write tests.yaml");
    win.settle();

    let ctx = win.ctx.clone();
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("customers".to_string())));
    win.settle();

    // Run tests first and verify passed results also survive model-to-grid swaps.
    assert!(win.app.run_protocol_tests(None, &ctx));
    win.wait_for_tests();
    assert_eq!(win.app.protocol_tests().counts(), (1, 0, 0));

    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn");
    win.click(edit_btn);
    win.focus_editor_surface();
    win.run(vec![press(egui::Key::Home, egui::Modifiers::NONE)]);
    win.run(vec![egui::Event::Text(
        "# dirty tests across model-grid switch\n".to_string(),
    )]);
    win.settle();
    win.leave_text_focus();

    assert!(win.app.back_to_model());
    win.settle();
    assert_eq!(
        win.app.protocol_tests().counts(),
        (1, 0, 0),
        "cached test results must survive back_to_model"
    );
    assert!(win
        .app
        .open_model_in_grid(&ctx, &Selection::Dataset("orders".to_string())));
    win.settle();
    assert_eq!(
        win.app.protocol_tests().counts(),
        (1, 0, 0),
        "cached test results must survive open_model_in_grid"
    );

    open_console_tab(&mut win, ConsoleTab::Editor, |w| &w.app, |w, e| w.run(e));
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml")
    );
    let (_, text) = win
        .app
        .chart_doc()
        .editor_buffer()
        .expect("dirty tests.yaml must survive model-to-grid table switch");
    assert!(
        text.contains("# dirty tests across model-grid switch"),
        "dirty tests.yaml text was lost across model-grid switch: {text}"
    );

    // Leaving the Protocol with unsaved tests.yaml must warn that tests.yaml is not
    // kept in Versions and require a second confirmation before discarding it.
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::Home);
    win.settle();
    let question = win
        .app
        .close_question()
        .expect("leaving with dirty tests.yaml must open the close question");
    assert!(
        question.keeps().contains("not kept in Versions"),
        "close question must honestly say tests.yaml is not kept in Versions: {}",
        question.keeps()
    );
    win.app.answer_close_question(
        &ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.settle();
    assert!(
        win.app
            .close_question()
            .is_some_and(|q| q.not_kept.is_some()),
        "first Close without saving over dirty tests.yaml must stay open with not_kept warning"
    );
    assert!(
        win.app.chart_doc().editor_buffer().is_some(),
        "dirty tests.yaml buffer must not be dropped on the first Close without saving"
    );
    win.app.answer_close_question(
        &ctx,
        brightfield_shell::overlays::CloseAnswer::CloseWithoutSaving,
    );
    win.settle();
    assert!(
        win.app.close_question().is_none(),
        "second Close without saving confirms discarding dirty tests.yaml"
    );
}

#[test]
fn dirty_tests_yaml_survives_internal_table_navigation_in_same_protocol() {
    use brightfield_shell::protocol::SpineRole;

    let (_held, root) = isolate("tests_view_dirty_internal_nav");
    let folder = root.join("two_tables");
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::create_dir_all(folder.join("data")).expect("data dir");
    std::fs::write(folder.join("data/orders.csv"), "id,amount\n1,10\n2,25\n").expect("orders.csv");
    std::fs::write(
        folder.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_csv_auto('data/orders.csv');\n",
    )
    .expect("01_orders.sql");
    std::fs::write(
        folder.join("models/02_summary.sql"),
        "CREATE OR REPLACE TABLE summary AS SELECT count(*) AS n, sum(amount) AS total FROM orders;\n",
    )
    .expect("02_summary.sql");
    std::fs::write(
        folder.join(arc::spec::MANIFEST_FILENAME),
        "name: two_tables\nengine: duckdb\nsteps:\n  - name: load_orders\n    sql: models/01_orders.sql\n  - name: build_summary\n    sql: models/02_summary.sql\n",
    )
    .expect("arcform.yaml");
    std::fs::write(
        folder.join("tests.yaml"),
        "- name: smoke\n  risk: Empty summary\n  checks:\n    - SELECT 1 WHERE (SELECT count(*) FROM summary) = 0\n",
    )
    .expect("tests.yaml");

    trust::Store::current()
        .trust(&folder)
        .expect("trust folder");

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &folder.to_string_lossy());
    win.settle();

    // Run once so both tables exist for internal table navigation.
    assert!(win.app.run_protocol(&ctx));
    let start = Instant::now();
    while win.app.run_in_progress() {
        assert!(start.elapsed() < TEST_PATIENCE, "timed out waiting for run");
        std::thread::sleep(Duration::from_millis(30));
        win.run(Vec::new());
    }
    win.settle();

    // Expand the spine to List width if needed so asset rows are clickable.
    if win.app.spine_rows().is_empty() {
        win.app.open_queue().ask_verb("cycle-navigator");
        win.settle();
    }
    let click_table = |win: &mut Window, name: &str| {
        let rect = win
            .app
            .spine_rows()
            .iter()
            .find(|r| r.role == SpineRole::Asset && r.label == name)
            .unwrap_or_else(|| panic!("spine drew no asset row labelled {name:?}"))
            .rect;
        win.click(rect.center());
    };

    click_table(&mut win, "orders");

    // Open tests.yaml in the Editor and type unsaved edits.
    open_console_tab(&mut win, ConsoleTab::Tests, |w| &w.app, |w, e| w.run(e));
    let edit_btn = win
        .text_pos("Edit tests.yaml")
        .expect("Edit tests.yaml button drawn");
    win.click(edit_btn);
    win.focus_editor_surface();
    win.run(vec![press(egui::Key::Home, egui::Modifiers::NONE)]);
    win.run(vec![egui::Event::Text(
        "# unsaved tests edit kept across tables\n".to_string(),
    )]);
    win.settle();
    win.leave_text_focus();
    assert!(
        win.app
            .chart_doc()
            .editor_buffer()
            .is_some_and(|(_, text)| text.contains("# unsaved tests edit kept across tables")),
        "tests.yaml buffer must hold the unsaved edit before moving tables"
    );

    // Move to the second table in the same Protocol: dirty tests.yaml must stay open
    // and editable rather than disappearing into Versions.
    click_table(&mut win, "summary");
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("tests.yaml")
    );
    let (_, text) = win
        .app
        .chart_doc()
        .editor_buffer()
        .expect("dirty tests.yaml buffer must survive internal table navigation");
    assert!(
        text.contains("# unsaved tests edit kept across tables"),
        "dirty tests.yaml text was lost across table move: {text}"
    );
}
