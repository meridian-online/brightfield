//! End-to-end checks for unsaved typed-asset `OperatorStep` overlays and
//! editable-Protocol save, pre-Run save, remove, and close paths across both
//! single-file and trusted manifest-opened Protocols.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_protocol::graph::AssetKind;
use brightfield_protocol::layout::Flow;
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::overlays::CloseAnswer;
use brightfield_shell::protocol::{SpineMarker, SpineRole, OFFLINE_VAR};
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::typed_sql::{OperatorStep, TypedAsset};
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{press, runner};

const PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-step-save-{}", std::process::id()));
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
        };
        win.settle();
        win
    }

    fn empty(history: &Path) -> Self {
        Self::over(Boot::empty(), history, runner())
    }

    fn frame(&mut self, events: Vec<egui::Event>, close: bool) {
        self.time += 1.0;
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 1200.0),
            )),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        if close {
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
        }
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.frame(events, false);
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn request_close(&mut self) {
        self.frame(Vec::new(), true);
        self.settle();
    }

    fn click(&mut self, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            egui::Event::PointerMoved(at),
            button(true),
            button(false),
        ]);
        self.settle();
    }

    fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
    }

    fn d_d(&mut self) {
        for _ in 0..2 {
            self.run(vec![
                press(egui::Key::D, egui::Modifiers::NONE),
                egui::Event::Text("d".to_owned()),
            ]);
            self.settle();
        }
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn open_protocol(&mut self, dir: &Path) {
        let ctx = self.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        self.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        self.settle();
    }

    fn wait_for_run(&mut self) {
        let start = Instant::now();
        while self.app.run_in_progress() {
            assert!(
                start.elapsed() < PATIENCE,
                "protocol run did not finish within {PATIENCE:?}"
            );
            std::thread::sleep(Duration::from_millis(25));
            self.run(Vec::new());
        }
        self.settle();
    }
}

fn checked_operator_step(
    op_ref: &str,
    with: serde_json::Value,
    description: Option<&str>,
) -> OperatorStep {
    let checked =
        arc::spec::check_operator_with(op_ref, &with).expect("check_operator_with resolves op");
    assert!(
        checked.valid,
        "{op_ref} with {with} should be valid, faults: {:?}",
        checked.faults
    );
    let assets = checked.assets.expect("valid check returns typed assets");
    OperatorStep {
        op_ref: op_ref.to_string(),
        with,
        reads: assets
            .reads
            .into_iter()
            .map(|a| TypedAsset {
                name: a.name,
                kind: a.kind,
            })
            .collect(),
        produces: assets
            .produces
            .into_iter()
            .map(|a| TypedAsset {
                name: a.name,
                kind: a.kind,
            })
            .collect(),
        description: description.map(str::to_string),
        secret_picks: std::collections::BTreeMap::new(),
    }
}

fn write_manifest_protocol(dir: &Path, comment: &str) {
    std::fs::create_dir_all(dir.join("models")).expect("models dir");
    std::fs::write(
        dir.join("models/base.sql"),
        "CREATE OR REPLACE TABLE base AS SELECT 1 AS id, 'alpha' AS label;\n",
    )
    .expect("base.sql");
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        format!(
            "{comment}\nname: manifest_ops\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n"
        ),
    )
    .expect("arcform.yaml");
}

#[test]
fn single_file_protocol_overlays_removes_and_saves_parquet_export_operator_step() {
    let (_held, root) = isolate("single_file_parquet_export");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner());

    // Initial save writes arcform.yaml so we can add a comment and verify arc
    // preserves it when recording the operator step.
    let ctx = win.ctx.clone();
    assert!(
        win.app.save_protocol(&ctx).is_some_and(|r| r.is_ok()),
        "initial single-file save succeeds"
    );
    win.settle();
    let manifest_path = folder.join(arc::spec::MANIFEST_FILENAME);
    let initial = std::fs::read_to_string(&manifest_path).expect("read arcform.yaml");
    let comment = "# keep this user comment";
    std::fs::write(&manifest_path, format!("{comment}\n{initial}")).expect("add comment");

    let op = checked_operator_step(
        "parquet_export@1",
        serde_json::json!({
            "input": "orders",
            "dest": "build/orders.parquet"
        }),
        Some("Export orders as Parquet"),
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app
            .keep_operator_step("export_orders".to_string(), op.clone(), &ctx),
        "keeping parquet_export operator step succeeds"
    );
    assert!(
        !win.app
            .keep_operator_step("Export_Orders".to_string(), op.clone(), &ctx),
        "a case-mismatched duplicate operator step name is refused rather than silently succeeding"
    );
    win.settle();

    // Graph overlays the File/Dataset output node and edge from orders.
    let graph = win.app.protocol_model().displayed_graph();
    let out_node = graph
        .nodes
        .values()
        .find(|n| n.label == "build/orders.parquet")
        .expect("build/orders.parquet node present in graph");
    assert!(
        matches!(out_node.kind, AssetKind::File | AssetKind::Dataset),
        "expected File or Dataset node, got {:?}",
        out_node.kind
    );
    assert_eq!(out_node.step.as_deref(), Some("export_orders"));
    let orders_node = graph
        .nodes
        .values()
        .find(|n| n.label == "orders" && n.kind == AssetKind::Table)
        .expect("orders table node");
    assert!(
        graph.edges.iter().any(|e| e.from == orders_node.id
            && e.to == out_node.id
            && e.via.as_deref() == Some("export_orders")),
        "edge from orders to build/orders.parquet via export_orders missing: {:?}",
        graph.edges
    );

    // Spine shows merged step+output asset with the not-recorded dot.
    let spine = win.app.protocol_model().spine();
    let step_row = spine
        .iter()
        .find(|r| r.step_id() == Some("export_orders"))
        .expect("export_orders step row on spine");
    assert_eq!(step_row.marker, SpineMarker::Unrecorded);
    let asset_row = spine
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "build/orders.parquet")
        .expect("build/orders.parquet asset row on spine");
    assert_eq!(asset_row.marker, SpineMarker::Unrecorded);
    assert!(win.app.has_unsaved_work());

    // remove-step (d d on the selected spine row) removes the unsaved operator step cleanly before Save.
    win.expand_spine();
    let asset_rect = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "build/orders.parquet")
        .expect("build/orders.parquet drawn on spine")
        .rect;
    win.click(asset_rect.center());
    assert_eq!(
        win.app
            .protocol_model()
            .removable_step()
            .map(String::as_str),
        Some("export_orders"),
        "selected unsaved operator output is removable"
    );
    win.d_d();
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "remove-step discards kept operator step"
    );
    assert!(
        !win.app
            .protocol_model()
            .spine()
            .iter()
            .any(|r| r.label == "export_orders" || r.label == "build/orders.parquet"),
        "removed unsaved operator step disappears from spine"
    );
    let before_save = std::fs::read_to_string(&manifest_path).expect("manifest before save");
    assert!(!before_save.contains("export_orders"));

    // Keep again and press Cmd+S to persist through arc operator record, preserving comments.
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .keep_operator_step("export_orders".to_string(), op, &ctx));
    win.settle();
    win.cmd_s();

    assert!(
        !win.app.has_unsaved_work(),
        "Cmd+S clears unsaved work after recording operator step"
    );
    let saved_yaml = std::fs::read_to_string(&manifest_path).expect("manifest after save");
    assert!(
        saved_yaml.contains(comment),
        "arc operator record preserves existing comments:\n{saved_yaml}"
    );
    assert!(
        saved_yaml.contains("name: export_orders")
            && saved_yaml.contains("op: parquet_export@1")
            && saved_yaml.contains("build/orders.parquet"),
        "saved manifest contains recorded operator step:\n{saved_yaml}"
    );

    // Adopted Protocol shows export_orders as recorded (not Unrecorded).
    let spine_after = win.app.protocol_model().spine();
    let saved_step_row = spine_after
        .iter()
        .find(|r| r.step_id() == Some("export_orders"))
        .expect("saved export_orders step row stays on spine after adopt");
    assert_ne!(saved_step_row.marker, SpineMarker::Unrecorded);
    assert!(
        spine_after
            .iter()
            .any(|r| r.role == SpineRole::Asset && r.label == "build/orders.parquet"),
        "saved build/orders.parquet stays on spine after adopt"
    );

    // Reopening the folder reads the saved operator step cleanly.
    let reopened = Boot::open(&manifest_path.to_string_lossy(), Flow::Vertical, None)
        .expect("reopen saved single-file protocol with op step");
    let win2 = Window::over(reopened, &root.join("history"), runner());
    assert!(
        win2.app
            .protocol_model()
            .spine()
            .iter()
            .any(|r| r.step_id() == Some("export_orders")),
        "reopened protocol keeps export_orders on spine"
    );
}

#[test]
fn trusted_manifest_opened_protocol_overlays_prompts_close_saves_and_pre_run_saves_operator_step() {
    let (_held, root) = isolate("manifest_opened_trusted");
    let dir = root.join("proto");
    let comment = "# author manifest comment";
    write_manifest_protocol(&dir, comment);
    trust::Store::current().trust(&dir).expect("trust dir");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);

    assert!(win.app.protocol_model().source().is_none());
    assert!(win.app.protocol_model().manifest_dir().is_some());
    assert_eq!(
        win.app
            .editable_protocol_dir()
            .and_then(|p| p.canonicalize().ok()),
        dir.canonicalize().ok()
    );
    assert!(win.app.has_editable_protocol());
    assert!(win.app.has_protocol_to_save());

    // Keep a Protocol-scoped http_fetch@1 operator step.
    let fetch_op = checked_operator_step(
        "http_fetch@1",
        serde_json::json!({
            "url": "https://example.com/feed.csv",
            "out": "raw/feed.csv"
        }),
        None,
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app
            .keep_operator_step("fetch_feed".to_string(), fetch_op, &ctx),
        "keeping Protocol-scoped operator step on trusted manifest Protocol succeeds"
    );
    win.settle();

    let spine = win.app.protocol_model().spine();
    let step_row = spine
        .iter()
        .find(|r| r.step_id() == Some("fetch_feed"))
        .expect("fetch_feed step row on spine");
    assert_eq!(step_row.marker, SpineMarker::Unrecorded);
    let file_row = spine
        .iter()
        .find(|r| r.role == SpineRole::Asset && r.label == "raw/feed.csv")
        .expect("raw/feed.csv asset row on spine");
    assert_eq!(file_row.marker, SpineMarker::Unrecorded);
    assert!(win.app.has_unsaved_work());

    // Closing triggers the unsaved-changes prompt naming the kept operator step.
    win.request_close();
    let question = win
        .app
        .close_question()
        .expect("close prompt opens over unsaved operator step");
    assert!(
        question
            .edits
            .iter()
            .any(|line| line.contains("fetch_feed")),
        "close prompt lists unsaved operator step: {:?}",
        question.edits
    );
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::KeepEditing);
    win.settle();
    assert!(win.app.close_question().is_none());

    // Cmd+S saves the unsaved operator step to arcform.yaml preserving comments.
    win.cmd_s();
    assert!(!win.app.has_unsaved_work());
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let saved_yaml = std::fs::read_to_string(&manifest_path).expect("read saved manifest");
    assert!(saved_yaml.contains(comment));
    assert!(saved_yaml.contains("name: fetch_feed"));
    assert!(saved_yaml.contains("op: http_fetch@1"));

    // Keep a local parquet_export@1 step on a fresh trusted manifest Protocol and
    // verify pre-Run Save persists it before running `arc run`.
    let run_dir = root.join("proto_run");
    write_manifest_protocol(&run_dir, "# pre-run comment");
    trust::Store::current()
        .trust(&run_dir)
        .expect("trust run_dir");
    win.open_protocol(&run_dir);
    let export_op = checked_operator_step(
        "parquet_export@1",
        serde_json::json!({
            "input": "base",
            "dest": "build/base.parquet"
        }),
        None,
    );
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .keep_operator_step("export_base".to_string(), export_op, &ctx));
    win.settle();
    assert!(win.app.has_unsaved_work());

    assert!(
        win.app.run_protocol(&ctx),
        "Run on trusted manifest Protocol with unsaved operator step starts after pre-Run Save"
    );
    win.wait_for_run();
    assert!(
        !win.app.has_unsaved_work(),
        "pre-Run Save cleared pending operator step"
    );
    let ran_yaml =
        std::fs::read_to_string(run_dir.join(arc::spec::MANIFEST_FILENAME)).expect("manifest");
    assert!(ran_yaml.contains("# pre-run comment"));
    assert!(ran_yaml.contains("name: export_base"));
    assert!(
        run_dir.join("build/base.parquet").is_file(),
        "arc run executed the pre-Run-saved parquet_export step"
    );
}

#[test]
fn write_nothing_operator_step_overlays_step_only_row_without_bogus_table_node() {
    let (_held, root) = isolate("write_nothing_op");

    // 1. Single-file Protocol.
    let data_dir = root.join("single");
    std::fs::create_dir_all(&data_dir).expect("single dir");
    let csv = data_dir.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");
    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut single = Window::over(boot, &root.join("history"), runner());

    let validate_op = checked_operator_step(
        "finetype_validate@1",
        serde_json::json!({
            "parquet": "build/orders.parquet",
            "schema": "schema.finetype.json"
        }),
        None,
    );
    assert!(
        validate_op.produces.is_empty(),
        "finetype_validate@1 produces no assets"
    );
    let ctx = single.ctx.clone();
    assert!(single.app.keep_operator_step(
        "validate_orders".to_string(),
        validate_op.clone(),
        &ctx
    ));
    single.settle();

    assert!(
        !single
            .app
            .protocol_model()
            .displayed_graph()
            .nodes
            .values()
            .any(|n| n.label == "validate_orders" && n.kind == AssetKind::Table),
        "write-nothing operator must not create a bogus Table node on single-file Protocol"
    );
    let single_row = single
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|r| r.role == SpineRole::Step && r.label == "validate_orders")
        .expect("write-nothing operator appears as step-only row on single-file spine");
    assert_eq!(single_row.marker, SpineMarker::Unrecorded);

    // 2. Trusted manifest-opened Protocol.
    let manifest_dir = root.join("manifest");
    write_manifest_protocol(&manifest_dir, "# validate test");
    trust::Store::current()
        .trust(&manifest_dir)
        .expect("trust manifest_dir");
    let mut manifest = Window::empty(&root.join("history"));
    manifest.open_protocol(&manifest_dir);
    let ctx = manifest.ctx.clone();
    assert!(manifest
        .app
        .keep_operator_step("validate_base".to_string(), validate_op, &ctx));
    manifest.settle();

    assert!(
        !manifest
            .app
            .protocol_model()
            .displayed_graph()
            .nodes
            .values()
            .any(|n| n.label == "validate_base" && n.kind == AssetKind::Table),
        "write-nothing operator must not create a bogus Table node on manifest-opened Protocol"
    );
    let manifest_row = manifest
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|r| r.role == SpineRole::Step && r.label == "validate_base")
        .expect("write-nothing operator appears as step-only row on manifest-opened spine");
    assert_eq!(manifest_row.marker, SpineMarker::Unrecorded);
}

#[test]
fn untrusted_manifest_protocol_is_not_editable_and_refuses_saving_or_recording() {
    let (_held, root) = isolate("untrusted_manifest");
    let dir = root.join("untrusted_proto");
    write_manifest_protocol(&dir, "# untrusted");
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let before = std::fs::read_to_string(&manifest_path).expect("read manifest");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);

    assert!(
        win.app.restricted().is_some(),
        "untrusted manifest Protocol opens restricted"
    );
    assert_eq!(win.app.editable_protocol_dir(), None);
    assert!(!win.app.has_editable_protocol());
    assert!(!win.app.has_protocol_to_save());

    let fetch_op = checked_operator_step(
        "http_fetch@1",
        serde_json::json!({
            "url": "https://example.com/feed.csv",
            "out": "raw/feed.csv"
        }),
        None,
    );
    let ctx = win.ctx.clone();
    assert!(
        !win.app
            .keep_operator_step("fetch_feed".to_string(), fetch_op, &ctx),
        "untrusted manifest Protocol refuses keeping an operator step"
    );
    assert!(win.app.chart_doc().typed_steps().is_empty());
    assert!(
        win.app.save_protocol(&ctx).is_none(),
        "untrusted manifest Protocol refuses save_protocol"
    );
    let after = std::fs::read_to_string(&manifest_path).expect("read manifest after");
    assert_eq!(before, after, "untrusted manifest must never be modified");
}

/// A window over a trusted Protocol in `dir` with one kept step no file holds, whose manifest is
/// then made read-only. `None` where this process ignores file permissions, so it cannot be.
fn kept_step_over_a_read_only_manifest(root: &Path, dir: &Path) -> Option<Window> {
    write_manifest_protocol(dir, "# read only");
    trust::Store::current().trust(dir).expect("trust dir");
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(dir);
    let fetch_op = checked_operator_step(
        "http_fetch@1",
        serde_json::json!({
            "url": "https://example.com/feed.csv",
            "out": "raw/feed.csv"
        }),
        None,
    );
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .keep_operator_step("fetch_feed".to_string(), fetch_op, &ctx));
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(brightfield_keys::Availability::Available)
    );

    let mut permissions = std::fs::metadata(&manifest_path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&manifest_path, permissions).unwrap();
    if std::fs::OpenOptions::new()
        .write(true)
        .open(&manifest_path)
        .is_ok()
    {
        eprintln!("this process ignores file permissions; the file cannot be made read-only");
        return None;
    }
    assert!(win.app.has_unsaved_work());
    Some(win)
}

/// Save is greyed over a Protocol whose file cannot be written, and stays live over one whose
/// folder is gone, where it says so in a banner.
#[test]
fn save_over_unsaved_work_reads_whether_the_protocols_folder_can_be_written() {
    use brightfield_keys::Availability;
    let (_held, root) = isolate("manifest_read_only");
    let dir = root.join("proto_read_only");
    let Some(win) = kept_step_over_a_read_only_manifest(&root, &dir) else {
        return;
    };
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(Availability::Missing(
            "Brightfield cannot save changes to this Protocol's folder.".to_owned()
        ))
    );

    std::fs::remove_dir_all(&dir).expect("the folder goes");
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(Availability::Available)
    );
}

/// The close question's Save, over a Protocol whose file cannot be written, gives the greyed
/// Save's reason and keeps the window and its step. A Save that then works takes the reason down.
#[test]
fn save_and_close_over_a_read_only_protocol_says_its_folder_cannot_be_written() {
    let (_held, root) = isolate("manifest_read_only_close");
    let dir = root.join("proto_read_only_close");
    let Some(mut win) = kept_step_over_a_read_only_manifest(&root, &dir) else {
        return;
    };
    win.request_close();
    assert!(win.app.close_question().is_some());
    let ctx = win.ctx.clone();
    win.app
        .answer_close_question(&ctx, CloseAnswer::SaveAndClose);
    win.settle();
    assert!(win.app.has_unsaved_work());
    let said: Vec<_> = win
        .app
        .notifications()
        .iter()
        .map(|n| (n.title.clone(), n.body.clone()))
        .collect();
    assert!(
        said.iter()
            .any(|(title, body)| title == "Could not save changes"
                && body.as_deref()
                    == Some("Brightfield cannot save changes to this Protocol's folder.")),
        "the close question's Save says something else: {said:?}"
    );

    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let mut permissions = std::fs::metadata(&manifest_path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    std::fs::set_permissions(&manifest_path, permissions).unwrap();
    win.app
        .save_protocol(&ctx)
        .expect("a Protocol to save")
        .expect("the Save works once the file can be written");
    win.settle();
    assert!(
        !win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not save changes"),
        "the failure outlived the Save that worked"
    );
}

#[test]
fn closing_manifest_opened_protocol_without_saving_keeps_unsaved_operator_step_and_leaves_disk_untouched(
) {
    let (_held, root) = isolate("manifest_close_without_saving");
    let dir = root.join("proto_close");
    write_manifest_protocol(&dir, "# keep clean");
    trust::Store::current().trust(&dir).expect("trust dir");
    let manifest_path = dir.join(arc::spec::MANIFEST_FILENAME);
    let before = std::fs::read_to_string(&manifest_path).expect("read manifest");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);

    let fetch_op = checked_operator_step(
        "http_fetch@1",
        serde_json::json!({
            "url": "https://example.com/feed.csv",
            "out": "raw/feed.csv"
        }),
        None,
    );
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .keep_operator_step("fetch_feed".to_string(), fetch_op, &ctx));
    win.settle();

    win.request_close();
    let question = win
        .app
        .close_question()
        .expect("close prompt opens over unsaved operator step");
    assert_eq!(question.file, arc::spec::MANIFEST_FILENAME);
    win.app
        .answer_close_question(&ctx, CloseAnswer::CloseWithoutSaving);
    win.settle();

    assert!(
        win.app.front_door_is_live(),
        "CloseWithoutSaving returns to the front door on trusted manifest-opened Protocol (not_kept={:?})",
        win.app.close_question().and_then(|q| q.not_kept.as_ref())
    );
    let after = std::fs::read_to_string(&manifest_path).expect("read manifest after close");
    assert_eq!(
        before, after,
        "CloseWithoutSaving leaves arcform.yaml untouched"
    );
    let history = brightfield_protocol::HistoryStore::At(root.join("history"))
        .open()
        .expect("open history store");
    let manifest_entries = history
        .entries_for_file(&manifest_path)
        .expect("read manifest history");
    assert!(
        manifest_entries.is_empty(),
        "CloseWithoutSaving must not record an unsaved version against arcform.yaml: {manifest_entries:?}"
    );
    let pending_key = dir.join(".brightfield-unsaved-steps.yaml");
    assert!(
        !pending_key.exists(),
        "companion history key must not create a file in the Protocol folder"
    );
    let pending_entries = history
        .entries_for_file(&pending_key)
        .expect("read pending steps history");
    assert_eq!(
        pending_entries.len(),
        1,
        "CloseWithoutSaving records the unsaved operator step under the companion key"
    );
    let recorded_text = history
        .read_for_file(&pending_key, &pending_entries[0].id)
        .expect("read recorded pending steps");
    assert!(
        recorded_text.contains("fetch_feed"),
        "companion history entry carries the unsaved operator step:\n{recorded_text}"
    );
}
