//! End-to-end window tests for the four model operator forms: `ydf@1`,
//! `ydf_apply@1`, `model_store@1`, and `sklearn_linear@1`.
//!
//! `model_store@1` runs natively inside arc and is exercised end to end
//! offline (saving a trained naive Bayes model to a folder and loading it back
//! with its library and version check). `ydf@1`, `ydf_apply@1`, and
//! `sklearn_linear@1` are found from the palette, validated, kept, and saved
//! offline, and an `#[ignore]`d test listed in `scripts/nightly-network.sh`
//! runs all three for real through `uv`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::{ydf, ydf_apply};
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use serde_json::{json, Value};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(1200);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-model-{}", std::process::id()));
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
    for sub in ["config", "protocols", "history"] {
        std::fs::create_dir_all(root.join(sub)).expect("scratch folder");
    }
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
    fn over_csv(csv: &Path, history: &Path, col: usize) -> Self {
        use_own_preview_gate_on_this_thread();
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open data file");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner()))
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
        win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col });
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
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn start_operator_from_palette(&mut self, words: &str, op_ref: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(words.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        let start = Instant::now();
        while self.app.making_operator().is_none() {
            assert!(
                start.elapsed() < DESCRIBE_PATIENCE,
                "no operator form opened for {words:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
        let making = self.app.making_operator().expect("operator form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, op_ref);
    }

    fn fill(&mut self, values: &[(&str, Value)]) {
        let making = self.app.making_operator_mut().expect("form open");
        for (key, value) in values {
            making.draft.with.insert((*key).to_string(), value.clone());
        }
        making.revalidate();
        self.settle();
    }

    fn enter(&mut self) {
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn click_at(&mut self, pos: egui::Pos2) {
        self.run(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.settle();
    }

    fn click_text(&mut self, label: &str) {
        let pos = self
            .last_text
            .iter()
            .find(|(_, text)| text == label)
            .map(|(p, _)| *p)
            .unwrap_or_else(|| panic!("no painted text {label:?} in {:?}", self.last_text));
        self.click_at(pos);
    }

    fn wait_for_model_summary(&mut self) -> brightfield_shell::model_summary::ModelSummary {
        self.app
            .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
        self.settle();
        if !self.last_text.iter().any(|(_, t)| t == "Step") {
            self.app.open_queue().ask_verb("toggle-inspector-rail");
            self.settle();
        }
        if !self.last_text.iter().any(|(_, t)| t == "Address")
            && self.last_text.iter().any(|(_, t)| t == "Step")
        {
            self.click_text("Step");
        }
        let start = Instant::now();
        loop {
            self.settle();
            if let Some(summary) = self.app.inspected_model_summary() {
                return summary.clone();
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "Inspector did not load model summary within 15s (texts: {:?})",
                self.last_text
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run_and_wait(&mut self) {
        let ctx = self.ctx.clone();
        assert!(self.app.run_protocol(&ctx), "Run is taken");
        let start = Instant::now();
        while self.app.run_in_progress()
            || self.app.secret_work_pending()
            || self.app.asset_work_pending()
        {
            assert!(
                start.elapsed() < RUN_PATIENCE,
                "the run did not finish within {RUN_PATIENCE:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
            self.run(Vec::new());
        }
        self.settle();
    }
}

fn saved_step(folder: &Path, name: &str) -> serde_yaml::Value {
    let text = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    let manifest: serde_yaml::Value = serde_yaml::from_str(&text).expect("arcform.yaml is YAML");
    manifest["steps"]
        .as_sequence()
        .expect("steps")
        .iter()
        .find(|step| step["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("no step named {name} in:\n{text}"))
        .clone()
}

const IRIS_CSV: &str = "\
species,petal_len,sepal_len\n\
setosa,1.4,5.1\n\
setosa,1.5,4.9\n\
setosa,1.3,4.7\n\
setosa,1.6,5.0\n\
versicolor,4.5,6.4\n\
versicolor,4.7,6.9\n\
versicolor,4.4,5.5\n\
versicolor,4.6,6.5\n\
virginica,5.8,6.7\n\
virginica,6.0,7.2\n\
virginica,5.6,6.3\n\
virginica,5.9,7.1\n";

#[test]
fn ydf_ydf_apply_and_sklearn_linear_are_found_filled_kept_and_saved() {
    let (_held, root) = isolate("ydf_sklearn_forms");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("iris.csv");
    std::fs::write(&csv, IRIS_CSV).expect("iris.csv");
    let mut win = Window::over_csv(&csv, &root.join("history"), 0);

    // 1. `ydf@1` found by palette alias (`Gradient boosted trees`).
    win.start_operator_from_palette("Gradient boosted trees", "ydf@1");
    {
        let making = win.app.making_operator().expect("ydf form open");
        assert_eq!(making.draft.step_name, "train_forest");
        assert_eq!(making.draft.with.get("out"), Some(&json!(ydf::DEFAULT_OUT)));
        assert!(!making.can_keep(), "incomplete ydf form keeps");
    }
    win.fill(&[
        ("train", json!("build/iris_train.parquet")),
        ("label", json!("species")),
        ("features", json!(["petal_len", "sepal_len"])),
        ("learner", json!("random_forest")),
        ("num_trees", json!(10)),
        ("model", json!("build/iris_forest")),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.enter();
    assert!(win.app.making_operator().is_none(), "Enter keeps ydf");

    // 2. `ydf_apply@1` found by palette alias (`load_model`).
    win.start_operator_from_palette("load_model", "ydf_apply@1");
    {
        let making = win.app.making_operator().expect("ydf_apply form open");
        assert_eq!(making.draft.step_name, "apply_forest");
        assert_eq!(
            making.draft.with.get("out"),
            Some(&json!(ydf_apply::DEFAULT_OUT))
        );
        assert!(!making.can_keep(), "incomplete ydf_apply form keeps");
    }
    win.fill(&[
        ("model", json!("build/iris_forest")),
        ("score", json!("build/iris_score.parquet")),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.enter();
    assert!(win.app.making_operator().is_none(), "Enter keeps ydf_apply");

    // 3. `sklearn_linear@1` found by palette alias (`LinearSVC`).
    win.start_operator_from_palette("LinearSVC", "sklearn_linear@1");
    {
        let making = win.app.making_operator().expect("sklearn_linear form open");
        assert_eq!(making.draft.step_name, "iris_model");
        assert_eq!(making.draft.with.get("table"), Some(&json!("iris")));
        assert_eq!(
            making.draft.with.get("target_column"),
            Some(&json!("species"))
        );
        assert_eq!(
            making.draft.with.get("algorithm"),
            Some(&json!("softmax_regression"))
        );
        assert!(
            making.can_keep(),
            "table-seeded sklearn_linear draft should pass immediately: {:?}",
            making.first_fault()
        );
    }
    win.enter();
    assert!(
        win.app.making_operator().is_none(),
        "Enter keeps sklearn_linear"
    );

    win.cmd_s();

    let ydf_step = saved_step(&folder, "train_forest");
    assert_eq!(ydf_step["op"].as_str(), Some("ydf@1"));
    assert_eq!(
        ydf_step["with"]["model"].as_str(),
        Some("build/iris_forest")
    );

    let apply_step = saved_step(&folder, "apply_forest");
    assert_eq!(apply_step["op"].as_str(), Some("ydf_apply@1"));
    assert_eq!(
        apply_step["with"]["model"].as_str(),
        Some("build/iris_forest")
    );

    let sk_step = saved_step(&folder, "iris_model");
    assert_eq!(sk_step["op"].as_str(), Some("sklearn_linear@1"));
    assert_eq!(sk_step["with"]["model"].as_str(), Some("iris_model"));
}

#[test]
fn model_store_saves_and_loads_a_trained_model_end_to_end() {
    let (_held, root) = isolate("model_store_roundtrip");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("iris.csv");
    std::fs::write(&csv, IRIS_CSV).expect("iris.csv");
    let mut win = Window::over_csv(&csv, &root.join("history"), 0);

    // Train a naive Bayes model table first, save and run it.
    let start = Instant::now();
    loop {
        win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        win.settle();
        win.run(vec![egui::Event::Text("GaussianNB".to_string())]);
        win.settle();
        win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        win.settle();
        if win.app.chart_doc().making().is_some() {
            break;
        }
        assert!(
            start.elapsed() < DESCRIBE_PATIENCE,
            "train form did not open; said={:?}",
            win.app.operation_said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(60)),
        "reads did not settle"
    );
    win.settle();
    win.enter();
    win.cmd_s();
    win.run_and_wait();

    // Read the trained model's library + version from the Inspector readout.
    let summary = win.wait_for_model_summary();
    assert_eq!(summary.algorithm, "naive_bayes");
    assert_eq!(summary.library, "duckdb");

    // 1. Save the model table with `model_store@1` via palette alias (`Model Writer`).
    win.start_operator_from_palette("Model Writer", "model_store@1");
    win.fill(&[
        ("table", json!("iris_model_species")),
        ("store", json!("models/iris_nb")),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.enter();
    win.cmd_s();
    win.run_and_wait();

    assert!(
        folder.join("models/iris_nb/model.parquet").is_file()
            && folder.join("models/iris_nb/model.json").is_file(),
        "model_store wrote model.parquet and model.json"
    );

    // 2. Load the saved model back into `loaded_nb` with `model_store@1` via (`Model Reader`).
    win.start_operator_from_palette("Model Reader", "model_store@1");
    win.fill(&[
        ("from", json!("models/iris_nb")),
        ("into", json!("loaded_nb")),
        ("library", json!(summary.library)),
        ("library_version", json!(summary.library_version)),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.enter();
    win.cmd_s();
    win.run_and_wait();

    let manifest = arc::spec::Manifest::load(&folder).expect("manifest loads");
    let db = manifest.db_path(&folder).expect("db path");
    let conn = duckdb::Connection::open(&db).expect("open db");
    let differing: i64 = conn
        .query_row(
            "SELECT count(*) FROM ( \
               (FROM iris_model_species EXCEPT ALL FROM loaded_nb) \
               UNION ALL \
               (FROM loaded_nb EXCEPT ALL FROM iris_model_species) \
             )",
            [],
            |r| r.get(0),
        )
        .expect("compare saved and loaded model tables");
    assert_eq!(
        differing, 0,
        "loaded model matches trained model row for row"
    );
    drop(conn);

    // 3. Apply the model loaded by `model_store@1` (`loaded_nb`) to `iris` via
    //    `apply-model`, verifying that operator-produced tables snapshot cleanly
    //    for live preview, Keep, Save, and Run.
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        if let Some(caret) = win
            .app
            .rail_collapse_rect(brightfield_workbench::arrangement::NAVIGATOR_RAIL)
        {
            win.click_at(caret.center());
        }
    }
    let iris_row = win
        .app
        .spine_rows()
        .iter()
        .find(|row| {
            row.role == brightfield_shell::protocol::SpineRole::Asset && row.label == "iris"
        })
        .expect("iris asset row in spine")
        .rect
        .center();
    win.click_at(iris_row);
    assert!(
        win.app.focus_pane(brightfield_workbench::PaneKey::new(
            brightfield_shell::data_grid::DATA
        )),
        "focus iris grid pane"
    );
    win.settle();
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 1 });
    win.settle();
    let pick_start = Instant::now();
    while win.app.spine_pick().is_none() {
        win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        win.settle();
        assert_eq!(win.app.open_overlay(), Some("palette"), "palette opened");
        win.run(vec![egui::Event::Text("predict_proba".to_string())]);
        win.settle();
        win.enter();
        if win.app.spine_pick().is_some() {
            break;
        }
        assert!(
            pick_start.elapsed() < DESCRIBE_PATIENCE,
            "apply-model spine pick did not open; said={:?}",
            win.app.operation_said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    // Move the spine pick to `loaded_nb` (selecting it by arrow keys).
    for _ in 0..8 {
        if win
            .app
            .spine_pick()
            .and_then(|p| p.under_cursor())
            .is_some_and(|c| c.table == "loaded_nb")
        {
            break;
        }
        win.run(vec![press(egui::Key::ArrowDown, egui::Modifiers::NONE)]);
        win.settle();
    }
    assert_eq!(
        win.app
            .spine_pick()
            .and_then(|p| p.under_cursor())
            .map(|c| c.table.as_str()),
        Some("loaded_nb"),
        "loaded_nb must be selectable in apply-model's spine pick"
    );
    let cols_deadline = Instant::now() + Duration::from_secs(30);
    while win
        .app
        .spine_pick()
        .and_then(|p| p.under_cursor())
        .is_some_and(|c| c.columns.is_none())
    {
        assert!(
            Instant::now() < cols_deadline,
            "loaded_nb columns never arrived in spine pick"
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    let loaded_cols = win
        .app
        .spine_pick()
        .and_then(|p| p.under_cursor())
        .and_then(|c| c.columns.clone())
        .expect("loaded_nb columns loaded in spine pick");
    for expected in [
        "algorithm",
        "target",
        "target_type",
        "class",
        "feature",
        "parameter",
        "value",
        "library",
        "library_version",
    ] {
        assert!(
            loaded_cols.iter().any(|c| c == expected),
            "spine_pick must describe loaded_nb's real columns, missing {expected} in {loaded_cols:?}"
        );
    }
    win.settle();
    win.enter();
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(60)),
        "apply-model over loaded_nb preview reads did not settle; said={:?}",
        win.app.operation_said()
    );
    win.settle();
    assert!(
        win.app.making().is_some(),
        "apply-model draft over loaded_nb must open; said={:?}",
        win.app.operation_said()
    );
    win.enter();
    // Before Save and Run, the kept step's own grid preview and row count must
    // load cleanly over the snapshotted `loaded_nb` operator table.
    let kept_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let preview = win.app.chart_doc().grid_preview();
        let ready = preview.is_some_and(|p| p.page().is_some() && p.refusal().is_none());
        let counted = win
            .app
            .chart_doc()
            .typed_steps()
            .iter()
            .find(|s| s.name == "iris_scored_loaded_nb")
            .and_then(|s| s.rows)
            .is_some();
        if ready && counted {
            break;
        }
        assert!(
            Instant::now() < kept_deadline,
            "kept iris_scored_loaded_nb preview or row count did not settle; refusal={:?}, rows={:?}",
            preview.and_then(|p| p.refusal()),
            win.app
                .chart_doc()
                .typed_steps()
                .iter()
                .find(|s| s.name == "iris_scored_loaded_nb")
                .and_then(|s| s.rows),
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    let kept_page = win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(|p| p.page())
        .expect("kept preview page");
    assert!(
        kept_page.columns.iter().any(|c| c.name == "prediction"),
        "kept preview must include prediction column: {:?}",
        kept_page
            .columns
            .iter()
            .map(|c| &c.name)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        win.app
            .chart_doc()
            .typed_steps()
            .iter()
            .find(|s| s.name == "iris_scored_loaded_nb")
            .and_then(|s| s.rows),
        Some(12),
        "kept iris_scored_loaded_nb row count must arrive before Run"
    );
    win.cmd_s();
    win.run_and_wait();

    let conn = duckdb::Connection::open(&db).expect("reopen db");
    let exact: i64 = conn
        .query_row(
            "SELECT count(*) FROM iris_scored_loaded_nb WHERE prediction = species",
            [],
            |r| r.get(0),
        )
        .expect("query scored iris predictions");
    assert_eq!(exact, 12, "loaded_nb scores all 12 iris rows accurately");
}

#[test]
fn sklearn_linear_over_unrun_kept_step_seeds_numeric_features_only() {
    let (_held, root) = isolate("sklearn_unrun_preview_types");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("customers.csv");
    std::fs::write(
        &csv,
        "name,city,plan,age,score,churned\n\
         Ada,Sydney,pro,34,91.5,no\n\
         Ben,Melbourne,free,28,62.0,yes\n\
         Cam,Brisbane,pro,41,88.0,no\n\
         Dee,Perth,free,23,55.5,yes\n",
    )
    .expect("customers.csv");
    let mut win = Window::over_csv(&csv, &root.join("history"), 3);

    // Keep an unrun SQL step (`cluster-rows`) so the grid in front is a preview
    // page (`front.facts` empty) rather than a loaded table.
    let start = Instant::now();
    while win.app.making().is_none() {
        win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        win.settle();
        win.run(vec![egui::Event::Text("k-means".to_string())]);
        win.settle();
        win.enter();
        if win.app.making().is_some() {
            break;
        }
        assert!(
            start.elapsed() < DESCRIBE_PATIENCE,
            "cluster-rows form did not open; said={:?}",
            win.app.operation_said()
        );
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(
        win.app.finish_operation_reads(Duration::from_secs(60)),
        "cluster-rows preview reads did not settle"
    );
    win.settle();
    win.enter();
    let deadline = Instant::now() + Duration::from_secs(15);
    while win
        .app
        .chart_doc()
        .grid_preview()
        .and_then(brightfield_shell::data_grid::GridPreview::page)
        .is_none()
    {
        assert!(Instant::now() < deadline, "kept step preview did not land");
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle();
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 5 });
    win.settle();

    win.start_operator_from_palette("Softmax regression", "sklearn_linear@1");
    let making = win.app.making_operator().expect("sklearn_linear open");
    assert_eq!(
        making.draft.with.get("target_column"),
        Some(&json!("churned"))
    );
    assert_eq!(
        making.draft.with.get("features"),
        Some(&json!(["age", "score", "cluster"])),
        "unrun preview step must seed only numeric features, not leading VARCHAR columns"
    );
}

#[test]
#[ignore = "needs `uv` and resolves YDF and scikit-learn from the network: \
            scripts/nightly-network.sh runs it"]
fn the_saved_ydf_ydf_apply_and_sklearn_linear_steps_run_through_uv() {
    let uv = std::process::Command::new("uv").arg("--version").output();
    assert!(
        uv.is_ok_and(|out| out.status.success()),
        "this test runs ydf, ydf_apply, and sklearn_linear for real, which needs `uv` on PATH"
    );

    let (_held, root) = isolate("ydf_sklearn_run");
    let folder = root.join("data");
    std::fs::create_dir_all(folder.join("build")).expect("build dir");
    let csv = folder.join("iris.csv");
    std::fs::write(&csv, IRIS_CSV).expect("iris.csv");

    let at = |path: &str| folder.join(path).display().to_string();
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (SELECT * FROM read_csv_auto('{}')) TO '{}' (FORMAT parquet);
         COPY (SELECT petal_len, sepal_len FROM read_csv_auto('{}')) TO '{}' (FORMAT parquet);",
        csv.display(),
        at("build/iris_train.parquet"),
        csv.display(),
        at("build/iris_score.parquet"),
    ))
    .expect("write Parquet inputs");

    let mut win = Window::over_csv(&csv, &root.join("history"), 0);

    // 1. Train & save a YDF forest.
    win.start_operator_from_palette("Gradient boosted trees", "ydf@1");
    win.fill(&[
        ("train", json!("build/iris_train.parquet")),
        ("label", json!("species")),
        ("features", json!(["petal_len", "sepal_len"])),
        ("learner", json!("cart")),
        ("model", json!("build/iris_forest")),
    ]);
    win.enter();

    // 2. Score new rows with `ydf_apply@1` from the saved forest.
    win.start_operator_from_palette("load_model", "ydf_apply@1");
    win.fill(&[
        ("model", json!("build/iris_forest")),
        ("score", json!("build/iris_score.parquet")),
    ]);
    win.enter();

    // 3. Train a softmax regression model into a DuckDB table with `sklearn_linear@1`.
    win.start_operator_from_palette("Softmax regression", "sklearn_linear@1");
    win.enter();

    win.cmd_s();
    win.run_and_wait();

    assert!(
        folder.join(ydf::DEFAULT_OUT).is_file(),
        "ydf wrote predictions"
    );
    assert!(
        folder.join("build/iris_forest/header.pb").is_file(),
        "ydf saved model directory"
    );
    assert!(
        folder.join(ydf_apply::DEFAULT_OUT).is_file(),
        "ydf_apply wrote scored predictions"
    );
    let scored_rows: i64 = conn
        .query_row(
            &format!(
                "SELECT count(*) FROM read_parquet('{}') WHERE prediction IS NOT NULL",
                at(ydf_apply::DEFAULT_OUT)
            ),
            [],
            |r| r.get(0),
        )
        .expect("read ydf_apply predictions");
    assert_eq!(scored_rows, 12);

    let manifest = arc::spec::Manifest::load(&folder).expect("manifest loads");
    let db = manifest.db_path(&folder).expect("db path");
    let db_conn = duckdb::Connection::open(&db).expect("open db");
    let sk_alg: String = db_conn
        .query_row("SELECT DISTINCT algorithm FROM iris_model", [], |r| {
            r.get(0)
        })
        .expect("sklearn_linear wrote iris_model");
    assert_eq!(sk_alg, "softmax_regression");
}
