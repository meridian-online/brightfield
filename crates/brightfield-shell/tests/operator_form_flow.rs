//! End-to-end window tests for the shared schema-driven operator form
//! (`operator_form.rs`), covering palette dispatch, Table / Protocol / Spine
//! starts, malformed YAML handling, multiline Enter vs Cmd+Enter, `minItems`
//! validation, kept-step correction, Esc discard, untrusted refusal, and Save.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::destination_picker;
use brightfield_shell::operator_form::{create_notice, field_id, OperatorFormMode};
use brightfield_shell::operator_ui::{
    slug_step_name, with_test_slots, OperatorBegin, OperatorDraft, OperatorFieldCx, OperatorStart,
    OperatorUi, Stage,
};
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-form-flow-{}", std::process::id()));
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
        let mut win = Self {
            app: MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
                .running_with(Some(runner))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    history.to_path_buf(),
                ))),
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
        };
        win.settle();
        win
    }

    fn empty(history: &Path) -> Self {
        Self::over(Boot::empty(), history, runner())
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
                egui::vec2(1440.0, 1200.0),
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

    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.last_text
            .iter()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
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
                "operator form did not open within {DESCRIBE_PATIENCE:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn open_protocol(&mut self, dir: &Path) {
        let ctx = self.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        self.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }
}

fn parquet_defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut map = BTreeMap::new();
    let table = begin.table.unwrap_or("table");
    map.insert(
        "dest".to_string(),
        serde_json::Value::String(format!("build/{table}.parquet")),
    );
    map
}

fn parquet_name(draft: &OperatorDraft) -> String {
    let table = draft
        .with
        .get("input")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("table");
    slug_step_name(&format!("export_{table}"))
}

static PARQUET_SLOT: OperatorUi = OperatorUi {
    op_name: "parquet_export",
    op_ref: "parquet_export@1",
    verb: "op-parquet-export",
    stage: Stage::Publish,
    icon: "download",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults: parquet_defaults,
    field_widget: None,
    name_rule: parquet_name,
    notes: None,
};

fn dlt_defaults(_: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut map = BTreeMap::new();
    map.insert(
        "out".to_string(),
        serde_json::Value::String("build/items.jsonl".to_string()),
    );
    map
}

fn dlt_name(_: &OperatorDraft) -> String {
    "fetch_api".to_string()
}

static DLT_SLOT: OperatorUi = OperatorUi {
    op_name: "dlt",
    op_ref: "dlt@1",
    verb: "op-dlt",
    stage: Stage::Connect,
    icon: "world-download",
    start: OperatorStart::Protocol,
    binding_specs: &[],
    defaults: dlt_defaults,
    field_widget: None,
    name_rule: dlt_name,
    notes: None,
};

fn splink_defaults(begin: &OperatorBegin<'_>) -> BTreeMap<String, serde_json::Value> {
    let mut inputs = Vec::new();
    if let Some(table) = begin.table {
        inputs.push(serde_json::json!({
            "role": "left",
            "path": format!("build/{table}.parquet")
        }));
    }
    if let Some((other, _)) = begin.taken.first() {
        inputs.push(serde_json::json!({
            "role": "right",
            "path": format!("build/{other}.parquet")
        }));
    }
    let mut map = BTreeMap::new();
    if !inputs.is_empty() {
        map.insert("inputs".to_string(), serde_json::Value::Array(inputs));
    }
    map.insert(
        "model".to_string(),
        serde_json::Value::String("models/match.json".to_string()),
    );
    map.insert(
        "out".to_string(),
        serde_json::Value::String("build/matches.parquet".to_string()),
    );
    map
}

fn splink_name(_: &OperatorDraft) -> String {
    "score_pairs".to_string()
}

/// A Spine-start slot over `splink@1`, under a verb of its own: production starts Splink from
/// the Protocol, and no production operator starts from the spine yet.
static SPLINK_SLOT: OperatorUi = OperatorUi {
    op_name: "splink",
    op_ref: "splink@1",
    verb: "op-splink-from-spine",
    stage: Stage::Model,
    icon: "git-merge",
    start: OperatorStart::Spine {
        primary_role: "inputs",
        extra_role: "inputs",
    },
    binding_specs: &[],
    defaults: splink_defaults,
    field_widget: None,
    name_rule: splink_name,
    notes: None,
};

fn write_manifest_protocol(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::write(
        dir.join("models/base.sql"),
        "CREATE OR REPLACE TABLE base AS SELECT 1 AS id, 'alpha' AS label;\n",
    )
    .expect("base.sql");
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        format!("name: {name}\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n"),
    )
    .expect("arcform.yaml");
}

#[test]
fn table_scoped_operator_from_palette_prefills_validates_keeps_on_enter_and_saves() {
    let (_held, root) = isolate("table_palette_flow");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");

    static SLOTS: [&OperatorUi; 1] = [&PARQUET_SLOT];
    with_test_slots(&SLOTS, || {
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
        let mut win = Window::over(boot, &root.join("history"), runner());

        // Open the command palette (Space), search for "parquet_export", and press Enter.
        win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        win.settle();
        assert_eq!(win.app.open_overlay(), Some("palette"));
        win.run(vec![egui::Event::Text("parquet_export".to_string())]);
        win.settle();
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.wait_for_operator_form();

        {
            let making = win.app.making_operator().expect("operator form open");
            assert_eq!(making.mode, OperatorFormMode::Create);
            assert_eq!(
                making
                    .draft
                    .with
                    .get("input")
                    .and_then(serde_json::Value::as_str),
                Some("orders"),
                "Table-scoped slot must pre-fill its input role from the table in view"
            );
            assert_eq!(
                making
                    .draft
                    .with
                    .get("dest")
                    .and_then(serde_json::Value::as_str),
                Some("build/orders.parquet")
            );
            assert!(
                making.can_keep(),
                "seeded parquet_export draft must pass live check_operator_with: {:?}",
                making.first_fault()
            );
        }
        assert!(
            win.last_text
                .iter()
                .any(|(_, t)| t.contains("No live preview")),
            "calm no-live-preview notice must draw; text={:?}",
            win.last_text
        );
        assert!(create_notice().contains("No live preview"));

        // Clear required `dest` -> live validation blocks Keep and Enter refuses.
        {
            let making = win.app.making_operator_mut().expect("form open");
            making.draft.with.remove("dest");
            making.revalidate();
            assert!(!making.can_keep());
        }
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.settle();
        assert!(
            win.app.making_operator().is_some(),
            "Enter on invalid form must leave the form open"
        );
        assert!(
            win.app.operation_said().is_some(),
            "refused Enter must report fault on status band"
        );

        // Restore `dest`, keep on Enter, and save on Cmd+S.
        {
            let making = win.app.making_operator_mut().expect("form open");
            making.draft.with.insert(
                "dest".to_string(),
                serde_json::Value::String("build/orders.parquet".to_string()),
            );
            making.revalidate();
            assert!(making.can_keep());
        }
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.settle();
        assert!(
            win.app.making_operator().is_none(),
            "Enter on valid form must keep and close the form"
        );
        assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
        assert_eq!(
            win.app.chart_doc().typed_steps()[0]
                .operator
                .as_ref()
                .map(|o| o.op_ref.as_str()),
            Some("parquet_export@1")
        );

        win.cmd_s();
        let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
            .expect("arcform.yaml written by Cmd+S");
        assert!(
            manifest.contains("op: parquet_export@1"),
            "saved manifest must hold op: parquet_export@1:\n{manifest}"
        );
        assert!(
            manifest.contains("build/orders.parquet"),
            "saved manifest must hold dest:\n{manifest}"
        );
    });
}

fn parquet_dest_field(key: &str, cx: &mut OperatorFieldCx<'_>, ui: &mut egui::Ui) -> bool {
    key == "dest" && destination_picker::operator_field(key, cx, ui, "parquet", false)
}

/// The export slot with its destination drawn by the shared picker.
static PARQUET_PICKED_SLOT: OperatorUi = OperatorUi {
    op_name: "parquet_export",
    op_ref: "parquet_export@1",
    verb: "op-parquet-export",
    stage: Stage::Publish,
    icon: "download",
    start: OperatorStart::Table { role: "input" },
    binding_specs: &[],
    defaults: parquet_defaults,
    field_widget: Some(parquet_dest_field),
    name_rule: parquet_name,
    notes: None,
};

#[test]
fn an_operators_destination_is_browsed_for_and_stays_on_this_computer() {
    let (_held, root) = isolate("operator_destination");
    let folder = root.join("sales");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");

    static SLOTS: [&OperatorUi; 1] = [&PARQUET_PICKED_SLOT];
    with_test_slots(&SLOTS, || {
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
        let mut win = Window::over(boot, &root.join("history"), runner());
        let ctx = win.ctx.clone();
        assert!(win.app.start_operator("op-parquet-export", &ctx));
        win.wait_for_operator_form();
        assert!(
            win.text_pos(destination_picker::BROWSE_REMOTE).is_none(),
            "an operator writes only inside the Protocol's folder"
        );

        let browse = win
            .text_pos(destination_picker::BROWSE)
            .expect("the destination has a Browse button");
        win.click(browse);
        assert_eq!(win.app.open_overlay(), Some("destination"));
        let held = win.app.held_protocol_dir().expect("a Protocol folder");
        let modal = win.app.destination_modal_mut().expect("the modal");
        assert_eq!(modal.local_path(), "build/orders.parquet");

        // Neither a path elsewhere nor one that climbs out can be continued with.
        for outside in ["elsewhere/all.parquet", "elsewhere/../../all.parquet"] {
            modal.take_local_pick(&root.join(outside), Some(&held));
            assert_eq!(
                modal.destination(Some(&held)),
                Err(destination_picker::INSIDE_ONLY)
            );
            assert_eq!(modal.outside(Some(&held)), None, "no folder is asked for");
        }
        win.settle();
        let go = win
            .text_pos(destination_picker::CONTINUE)
            .expect("Continue is drawn");
        win.click(go);
        assert_eq!(win.app.open_overlay(), Some("destination"));
        assert!(win.text_pos(destination_picker::INSIDE_ONLY).is_some());

        let modal = win.app.destination_modal_mut().expect("the modal");
        modal.take_local_pick(&held.join("out/all.parquet"), Some(&held));
        win.settle();
        let go = win
            .text_pos(destination_picker::CONTINUE)
            .expect("Continue is drawn");
        win.click(go);

        assert_eq!(win.app.open_overlay(), None);
        let making = win.app.making_operator().expect("the form is still open");
        assert_eq!(
            making.draft.with.get("dest"),
            Some(&serde_json::json!("out/all.parquet"))
        );
        assert!(making.can_keep(), "{:?}", making.first_fault());

        // The form holds a path typed in its own field to the same rule.
        let elsewhere = root.join("all.parquet").to_string_lossy().into_owned();
        let as_address = format!("file://{}/out/all.parquet", held.display());
        for (path, keeps) in [
            (elsewhere.as_str(), false),
            ("s3://bucket/all.parquet", false),
            (as_address.as_str(), false),
            ("out/again.parquet", true),
            ("~/all.parquet", false),
            ("../all.parquet", false),
            ("out/all.parquet", true),
        ] {
            let making = win.app.making_operator_mut().expect("the form is open");
            making.take_destination("dest", path);
            win.settle();
            let making = win.app.making_operator().expect("the form is open");
            assert_eq!(making.can_keep(), keeps, "{path}");
            if !keeps {
                let why = making.first_fault().expect("a refusal");
                assert!(why.contains(destination_picker::INSIDE_ONLY), "{why}");
            }
        }
    });
}

#[test]
fn protocol_scoped_dlt_handles_bad_yaml_insert_example_multiline_enter_and_save() {
    let (_held, root) = isolate("dlt_manifest_flow");
    let proto = root.join("proto");
    write_manifest_protocol(&proto, "dlt_proto");
    trust::Store::current().trust(&proto).expect("trust proto");

    static SLOTS: [&OperatorUi; 1] = [&DLT_SLOT];
    with_test_slots(&SLOTS, || {
        let mut win = Window::empty(&root.join("history"));
        win.open_protocol(&proto);

        let ctx = win.ctx.clone();
        assert!(
            win.app.start_operator("op-dlt", &ctx),
            "Protocol-scoped slot must start on trusted manifest Protocol: {:?}",
            win.app.operation_said()
        );
        win.wait_for_operator_form();

        // Enter malformed YAML into dlt.source -> preserves buffer, blocks Keep.
        let bad_yaml = "client:\n  base_url: \"unterminated\n";
        {
            let making = win.app.making_operator_mut().expect("dlt form open");
            making.set_yaml_field("source", bad_yaml);
            assert!(!making.can_keep());
            assert_eq!(
                making.yaml_buffers.get("source").map(String::as_str),
                Some(bad_yaml)
            );
            assert!(!making.faults_for_path("source").is_empty());
        }
        win.settle();

        // Click "Insert example" button in the rendered UI to populate valid YAML.
        let insert_pos = win
            .text_pos("Insert example")
            .expect("Insert example button must be rendered for dlt.source");
        win.click(insert_pos);

        {
            let making = win.app.making_operator().expect("dlt form open");
            assert!(
                making.faults_for_path("source").is_empty(),
                "Insert example must clear source faults: {:?}",
                making.faults_for_path("source")
            );
            assert!(
                making.can_keep(),
                "Insert example + seeded out must enable Keep: {:?}",
                making.first_fault()
            );
        }

        // Focus the multiline YAML textarea and send bare Enter -> inserts newline,
        // does NOT keep/close the form.
        win.ctx.memory_mut(|m| m.request_focus(field_id("source")));
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.settle();
        assert!(
            win.app.making_operator().is_some(),
            "bare Enter inside multiline YAML textarea must not submit the form"
        );

        // Cmd+Enter keeps the step even while the multiline YAML textarea has focus.
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        win.settle();
        assert!(
            win.app.making_operator().is_none(),
            "Cmd+Enter must keep the valid dlt step"
        );
        assert_eq!(win.app.chart_doc().typed_steps().len(), 1);

        // Cmd+S writes op: dlt@1 to arcform.yaml.
        win.cmd_s();
        let manifest = std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
            .expect("arcform.yaml readable");
        assert!(
            manifest.contains("op: dlt@1"),
            "saved manifest must hold op: dlt@1:\n{manifest}"
        );
    });
}

#[test]
fn spine_scoped_splink_picks_second_table_and_validates_min_items() {
    use crate::support::operations::OpWindow;
    agent_protocol::arc_stores();

    static SLOTS: [&OperatorUi; 1] = [&SPLINK_SLOT];
    with_test_slots(&SLOTS, || {
        // Prepare a two-table data-file Protocol before opening the window
        // (matching `tests/spine_pick.rs`), so both `orders` and `customers`
        // sit on the spine for SpinePick.
        let mut win =
            OpWindow::on_inline_csv_prepared("orders.csv", "id,amount\n1,10\n2,20\n", |dir| {
                let opened =
                    brightfield_shell::data_file::open(&dir.join("orders.csv").to_string_lossy())
                        .expect("open orders.csv");
                opened.protocol.save_to(dir).expect("save Protocol");
                brightfield_shell::operation::record_sql(
                    &runner(),
                    dir,
                    "SELECT id, amount FROM orders",
                    "customers",
                )
                .expect("record second table step");
            });
        win.cursor_on("id");

        let ctx = win.ctx.clone();
        assert!(
            win.app.start_operator("op-splink-from-spine", &ctx),
            "Spine-scoped slot must start: {:?}",
            win.app.operation_said()
        );
        let start = Instant::now();
        while win.app.spine_pick().is_none() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "spine pick did not open within {DESCRIBE_PATIENCE:?}; said={:?}",
                win.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            win.run(Vec::new());
        }
        win.settle();

        // Wait for candidate columns to load, then press Enter to take the picked table.
        let start = Instant::now();
        loop {
            win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
            win.settle();
            if win.app.making_operator().is_some() {
                break;
            }
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "taking spine pick did not open splink form; said={:?}",
                win.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        {
            let making = win.app.making_operator_mut().expect("splink form open");
            assert!(making.can_keep(), "seeded splink draft must pass");

            // Removing all inputs violates minItems: 1 and blocks Keep.
            making.clear_array_field("inputs", true);
            assert!(!making.can_keep());
            assert!(!making.faults_for_path("inputs").is_empty());

            // Restoring a valid input enables Keep again.
            making.draft.with.insert(
                "inputs".to_string(),
                serde_json::json!([{ "role": "left", "path": "build/orders.parquet" }]),
            );
            making.revalidate();
            assert!(making.can_keep());
        }

        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.settle();
        assert!(win.app.making_operator().is_none());
        assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
        assert_eq!(
            win.app.chart_doc().typed_steps()[0]
                .operator
                .as_ref()
                .map(|o| o.op_ref.as_str()),
            Some("splink@1")
        );
    });
}

#[test]
fn esc_discards_form_untrusted_refuses_and_document_swap_clears_making_operator() {
    let (_held, root) = isolate("esc_untrusted_swap");
    let untrusted_dir = root.join("untrusted");
    let trusted_a = root.join("trusted_a");
    let trusted_b = root.join("trusted_b");
    write_manifest_protocol(&untrusted_dir, "untrusted_proto");
    write_manifest_protocol(&trusted_a, "trusted_a");
    write_manifest_protocol(&trusted_b, "trusted_b");
    trust::Store::current().trust(&trusted_a).expect("trust a");
    trust::Store::current().trust(&trusted_b).expect("trust b");

    static SLOTS: [&OperatorUi; 1] = [&DLT_SLOT];
    with_test_slots(&SLOTS, || {
        let mut win = Window::empty(&root.join("history"));

        // 1. Untrusted Protocol refuses operator start calmly.
        win.open_protocol(&untrusted_dir);
        let ctx = win.ctx.clone();
        assert!(
            !win.app.start_operator("op-dlt", &ctx),
            "untrusted Protocol must refuse operator creation"
        );
        assert!(win.app.making_operator().is_none());
        assert!(win.app.operation_said().is_some());

        // 2. Trusted Protocol opens form, Esc discards it without keeping.
        win.open_protocol(&trusted_a);
        let ctx = win.ctx.clone();
        assert!(win.app.start_operator("op-dlt", &ctx));
        win.wait_for_operator_form();
        win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
        win.settle();
        assert!(win.app.making_operator().is_none());
        assert!(win.app.chart_doc().typed_steps().is_empty());

        // 3. Reopen form, then swap documents -> making_operator is cleared.
        let ctx = win.ctx.clone();
        assert!(win.app.start_operator("op-dlt", &ctx));
        win.wait_for_operator_form();
        assert!(win.app.making_operator().is_some());
        win.open_protocol(&trusted_b);
        assert!(
            win.app.making_operator().is_none(),
            "document swap must clear making_operator"
        );
    });
}

#[test]
fn starting_same_operator_over_its_kept_step_reopens_for_correction() {
    let (_held, root) = isolate("correct_kept_operator");
    let proto = root.join("proto");
    write_manifest_protocol(&proto, "correct_proto");
    trust::Store::current().trust(&proto).expect("trust proto");

    static SLOTS: [&OperatorUi; 1] = [&DLT_SLOT];
    with_test_slots(&SLOTS, || {
        let mut win = Window::empty(&root.join("history"));
        win.open_protocol(&proto);

        let ctx = win.ctx.clone();
        assert!(win.app.start_operator("op-dlt", &ctx));
        win.wait_for_operator_form();
        {
            let making = win.app.making_operator_mut().expect("dlt form open");
            assert!(making.insert_example_for_field("source"));
            assert!(making.can_keep());
        }
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        win.settle();
        assert_eq!(win.app.chart_doc().typed_steps().len(), 1);
        assert_eq!(
            win.app.chart_doc().typed_steps()[0]
                .operator
                .as_ref()
                .and_then(|o| o.with.get("out"))
                .and_then(serde_json::Value::as_str),
            Some("build/items.jsonl")
        );

        // Starting the same operator while its kept step is selected reopens
        // that kept step for correction in place.
        let ctx = win.ctx.clone();
        assert!(win.app.start_operator("op-dlt", &ctx));
        win.wait_for_operator_form();
        {
            let making = win
                .app
                .making_operator_mut()
                .expect("reopened for correction");
            assert_eq!(making.corrects.as_deref(), Some("fetch_api"));
            making.draft.with.insert(
                "out".to_string(),
                serde_json::Value::String("build/items_v2.jsonl".to_string()),
            );
            making.revalidate();
            assert!(making.can_keep());
        }
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        win.settle();
        assert_eq!(
            win.app.chart_doc().typed_steps().len(),
            1,
            "correcting kept step must replace it in place"
        );
        assert_eq!(
            win.app.chart_doc().typed_steps()[0]
                .operator
                .as_ref()
                .and_then(|o| o.with.get("out"))
                .and_then(serde_json::Value::as_str),
            Some("build/items_v2.jsonl")
        );
    });
}
