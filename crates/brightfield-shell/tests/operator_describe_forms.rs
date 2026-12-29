//! End-to-end window tests for `describe_write@1` and `datapackage_describe@1`:
//! palette discovery, folder-bounded Browse…, Keep, Save, Run to real output
//! files on disk, and Edit step in place.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::destination_picker;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(180);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-describe-{}", std::process::id()));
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
                egui::vec2(1440.0, 2000.0),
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

    fn wait_for_operator_form(&mut self) {
        let start = Instant::now();
        while self.app.making_operator().is_none() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "timed out waiting for operator form; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        let start = Instant::now();
        while self.app.making_operator().is_some() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "timed out waiting for operator save; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn wait_for_run(&mut self) {
        let start = Instant::now();
        while self.app.run_in_progress() || self.app.secret_work_pending() {
            assert!(
                start.elapsed() < RUN_PATIENCE,
                "timed out waiting for Protocol run"
            );
            std::thread::sleep(Duration::from_millis(30));
            self.run(Vec::new());
        }
        self.settle();
    }
}

#[test]
fn describe_write_palette_browse_keep_save_and_run_writes_dictionary_schema_and_lineage() {
    let (_held, root) = isolate("describe_write_e2e");
    let folder = root.join("sales");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(
        &csv,
        "order_id,amount,region\n101,42.50,north\n102,19.00,south\n103,88.25,north\n",
    )
    .expect("orders.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner());
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // Find describe_write from the command palette using an alias ("data dictionary").
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("data dictionary".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator().expect("describe_write form open");
        assert_eq!(making.draft.op_name, "describe_write");
        assert_eq!(making.draft.op_ref, "describe_write@1");
        assert_eq!(
            making
                .draft
                .with
                .get("input")
                .and_then(serde_json::Value::as_str),
            Some("orders")
        );
        assert_eq!(
            making
                .draft
                .with
                .get("dictionary")
                .and_then(serde_json::Value::as_str),
            Some("exports/orders.md")
        );
        assert_eq!(making.draft.step_name, "describe_orders");
    }

    // Folder-bounded Browse… refuses paths outside the Protocol folder.
    let browse = win
        .text_pos(destination_picker::BROWSE)
        .expect("Browse button drawn for dictionary");
    win.click(browse);
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let held_dir = win.app.held_protocol_dir().expect("Protocol dir");
    {
        let modal = win.app.destination_modal_mut().expect("destination modal");
        assert_eq!(modal.local_path(), "exports/orders.md");
        modal.take_local_pick(&root.join("outside.md"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)),
            Err(destination_picker::INSIDE_ONLY)
        );
        modal.take_local_pick(&held_dir.join("exports/orders_dict.md"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)).map(|d| d.path),
            Ok("exports/orders_dict.md".to_string())
        );
    }
    win.settle();
    let go = win
        .text_pos(destination_picker::CONTINUE)
        .expect("Continue button");
    win.click(go);
    assert_eq!(win.app.open_overlay(), None);

    // Also configure schema and lineage so one Run produces all three outputs.
    {
        let making = win
            .app
            .making_operator_mut()
            .expect("describe_write form still open");
        making.draft.with.insert(
            "schema".to_string(),
            serde_json::json!("exports/orders.schema.json"),
        );
        making.draft.with.insert(
            "lineage".to_string(),
            serde_json::json!("exports/lineage.json"),
        );
        making.revalidate();
        assert!(making.can_keep(), "fault: {:?}", making.first_fault());
    }
    win.settle();

    // Keep with Enter, verify nothing written yet, then Save with Cmd+S.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(!folder.join("exports").exists());
    win.cmd_s();
    assert!(!folder.join("exports").exists());

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: describe_write@1")
            && manifest.contains("dictionary: exports/orders_dict.md")
            && manifest.contains("schema: exports/orders.schema.json")
            && manifest.contains("lineage: exports/lineage.json"),
        "manifest must record describe_write@1 with all three outputs:\n{manifest}"
    );

    // Run end-to-end and verify all three files land with valid content.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let dict_text = std::fs::read_to_string(folder.join("exports/orders_dict.md"))
        .expect("Run must write data dictionary");
    assert!(
        dict_text.contains("order_id")
            && dict_text.contains("amount")
            && dict_text.contains("region"),
        "data dictionary must list the table's columns:\n{dict_text}"
    );

    let schema_text = std::fs::read_to_string(folder.join("exports/orders.schema.json"))
        .expect("Run must write JSON Schema");
    let schema_json: serde_json::Value =
        serde_json::from_str(&schema_text).expect("schema must be valid JSON");
    assert!(
        schema_json.get("properties").is_some(),
        "JSON Schema must hold properties: {schema_json}"
    );

    let lineage_text = std::fs::read_to_string(folder.join("exports/lineage.json"))
        .expect("Run must write lineage JSON");
    let lineage_json: serde_json::Value =
        serde_json::from_str(&lineage_text).expect("lineage must be valid JSON");
    assert!(
        lineage_json
            .get("steps")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|steps| !steps.is_empty()),
        "lineage must list Protocol steps: {lineage_json}"
    );

    // Edit step in place to write a CSV dictionary too.
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_edit_operator_step("describe_orders", &ctx),
        "Edit step should open: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making.draft.with.insert(
            "dictionary".to_string(),
            serde_json::json!("exports/orders_dict.csv"),
        );
        making.revalidate();
        assert!(making.can_keep(), "fault: {:?}", making.first_fault());
    }
    win.settle();
    win.cmd_s();

    let updated = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("updated manifest");
    assert!(
        updated.contains("dictionary: exports/orders_dict.csv"),
        "{updated}"
    );
}

#[test]
fn datapackage_describe_palette_keep_save_and_run_writes_descriptor() {
    let (_held, root) = isolate("datapackage_describe_e2e");
    let folder = root.join("pkg");
    std::fs::create_dir_all(folder.join("models")).expect("models dir");
    std::fs::create_dir_all(folder.join("data")).expect("data dir");

    // Create a real Parquet file in data/orders.parquet using DuckDB.
    let parquet_path = folder.join("data/orders.parquet");
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (SELECT 1::INTEGER AS id, 'north'::VARCHAR AS region, 42.5::DOUBLE AS amount \
         UNION ALL SELECT 2, 'south', 19.0) TO '{}' (FORMAT PARQUET);",
        parquet_path.display().to_string().replace('\'', "''")
    ))
    .expect("write orders.parquet");

    // Curated overrides sidecar required by datapackage_describe@1.
    std::fs::write(
        folder.join("datapackage.overrides.json"),
        r#"{
  "name": "orders",
  "title": "Sample orders",
  "description": "Orders fixture for datapackage_describe end-to-end test."
}
"#,
    )
    .expect("write overrides");

    std::fs::write(
        folder.join("models/01_orders.sql"),
        "CREATE OR REPLACE TABLE orders AS SELECT * FROM read_parquet('data/orders.parquet');\n",
    )
    .expect("write model sql");
    std::fs::write(
        folder.join(arc::spec::MANIFEST_FILENAME),
        "name: orders_pkg\nengine: duckdb\nsteps:\n  - name: load_orders\n    sql: models/01_orders.sql\n",
    )
    .expect("write arcform.yaml");

    // Trust this Protocol folder so it opens editable and runnable.
    trust::Store::current()
        .trust(&folder)
        .expect("trust folder");

    let mut win = Window::over(Boot::empty(), &root.join("history"), runner());
    let ctx = win.ctx.clone();
    win.app.open_protocol_path(&ctx, &folder.to_string_lossy());
    win.settle();

    // Find datapackage_describe from the command palette.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Data Package".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win
            .app
            .making_operator_mut()
            .expect("datapackage_describe form open");
        assert_eq!(making.draft.op_name, "datapackage_describe");
        assert_eq!(making.draft.op_ref, "datapackage_describe@1");
        assert_eq!(
            making
                .draft
                .with
                .get("out")
                .and_then(serde_json::Value::as_str),
            Some("datapackage.json")
        );
        assert!(
            !making.can_keep(),
            "parquet and overrides are required before Keep"
        );

        making.draft.with.insert(
            "parquet".to_string(),
            serde_json::json!("data/orders.parquet"),
        );
        making.draft.with.insert(
            "overrides".to_string(),
            serde_json::json!("datapackage.overrides.json"),
        );
        making.revalidate();
        assert!(making.can_keep(), "fault: {:?}", making.first_fault());
    }
    win.settle();

    // Keep with Enter and Save with Cmd+S.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    win.cmd_s();

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml updated");
    assert!(
        manifest.contains("op: datapackage_describe@1")
            && manifest.contains("parquet: data/orders.parquet")
            && manifest.contains("overrides: datapackage.overrides.json")
            && manifest.contains("out: datapackage.json"),
        "manifest must record datapackage_describe@1:\n{manifest}"
    );

    // Run end-to-end and verify datapackage.json is written and valid.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let dp_text = std::fs::read_to_string(folder.join("datapackage.json"))
        .expect("Run must write datapackage.json");
    let dp: serde_json::Value =
        serde_json::from_str(&dp_text).expect("datapackage.json must be valid JSON");
    assert_eq!(
        dp.get("name").and_then(serde_json::Value::as_str),
        Some("orders")
    );
    assert!(
        dp.get("resources")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|resources| !resources.is_empty()),
        "datapackage.json must list described resources: {dp}"
    );
}
