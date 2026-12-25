//! The forecast (`statsforecast@1`) and recommend (`surprise@1`) operator forms, end to end:
//! each is found from the palette by a word of arc's for it, filled, kept with Enter and saved
//! as an `op:` step. One more test, which needs `uv` and the network and so runs in the
//! nightly, saves both steps and runs them for real.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::{field_id, OperatorFormMode};
use brightfield_shell::operator_ui::{statsforecast, surprise};
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
/// The first run resolves statsforecast and Surprise from the network before it fits anything.
const RUN_PATIENCE: Duration = Duration::from_secs(1200);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-forecast-{}", std::process::id()));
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
    /// A window over `csv`, opened as a data file, whose folder becomes the Protocol's.
    fn over_csv(csv: &Path, history: &Path) -> Self {
        use_own_preview_gate_on_this_thread();
        let boot = Boot::data_file(&csv.to_string_lossy()).expect("open the data file");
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

    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.last_text
            .iter()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn drew(&self, needle: &str) -> bool {
        self.last_text.iter().any(|(_, text)| text == needle)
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

    /// Open the palette, type `words` and take the first row, then wait for the operator form
    /// arc's description opens.
    fn start_from_palette(&mut self, words: &str) {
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
                "no operator form opened for {words:?} within {DESCRIBE_PATIENCE:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    /// Set `with:` keys on the open form's draft and check it again, as an edit does.
    fn fill(&mut self, values: &[(&str, serde_json::Value)]) {
        let making = self.app.making_operator_mut().expect("a form is open");
        for (key, value) in values {
            making.draft.with.insert((*key).to_string(), value.clone());
        }
        making.revalidate();
        // Drawn again, so a position read next is where the filled form puts it.
        self.settle();
    }

    fn with_value(&self, key: &str) -> Option<serde_json::Value> {
        self.app
            .making_operator()
            .and_then(|making| making.draft.with.get(key).cloned())
    }

    /// Enter on the open form: keeps a valid draft, and nothing otherwise.
    fn enter(&mut self) {
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn wait_for_run(&mut self) {
        let start = Instant::now();
        while self.app.run_in_progress() || self.app.secret_work_pending() {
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

/// The saved manifest's step named `name`, as arc reads it back.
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

const SALES_CSV: &str = "shop,month,sales\nnorth,2024-01-01,1\nnorth,2024-02-01,2\n";
const RATINGS_CSV: &str = "viewer,film,stars\n1,film0,4\n1,film1,2\n2,film0,5\n";

#[test]
fn the_forecast_form_is_found_kept_and_saved() {
    let (_held, root) = isolate("forecast_form");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("sales.csv");
    std::fs::write(&csv, SALES_CSV).expect("sales.csv");
    let mut win = Window::over_csv(&csv, &root.join("history"));

    win.start_from_palette("ARIMA");
    {
        let making = win.app.making_operator().expect("forecast form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "statsforecast@1");
        assert_eq!(making.draft.step_name, "forecast");
        // It reads a Parquet file, so the table in front fills nothing.
        assert_eq!(making.draft.with.len(), 1, "{:?}", making.draft.with);
        assert!(!making.can_keep(), "a form with no file or horizon keeps");
    }
    assert_eq!(
        win.with_value("out"),
        Some(serde_json::json!(statsforecast::DEFAULT_OUT))
    );
    assert!(
        win.drew("Forecast a time series with statsforecast"),
        "the form's header reads arc's title"
    );

    // Enter keeps nothing while the required fields are blank.
    win.enter();
    assert!(win.app.making_operator().is_some());

    win.fill(&[
        ("input", serde_json::json!("build/sales.parquet")),
        ("series", serde_json::json!("shop")),
        ("time", serde_json::json!("month")),
        ("value", serde_json::json!("sales")),
        ("horizon", serde_json::json!(3)),
        ("model", serde_json::json!("seasonal_naive")),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );

    // An interval level, typed into a row of the list: written as the integer arc expects.
    let add = win.text_pos("+ Add").expect("the levels list's + Add");
    win.click(add);
    assert_eq!(win.with_value("levels"), Some(serde_json::json!([""])));
    assert!(
        win.app.making_operator().is_some_and(|m| !m.can_keep()),
        "a blank level keeps"
    );
    win.ctx
        .memory_mut(|m| m.request_focus(field_id("levels[0]")));
    win.run(Vec::new());
    win.run(vec![egui::Event::Text("9x".to_string())]);
    win.settle();
    assert_eq!(win.with_value("levels"), Some(serde_json::json!(["9x"])));
    assert!(win.app.making_operator().is_some_and(|m| !m.can_keep()));
    win.run(vec![press(egui::Key::Backspace, egui::Modifiers::NONE)]);
    win.run(vec![egui::Event::Text("0".to_string())]);
    win.settle();
    assert_eq!(win.with_value("levels"), Some(serde_json::json!([90])));
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.ctx
        .memory_mut(|m| m.surrender_focus(field_id("levels[0]")));
    win.run(Vec::new());

    win.enter();
    assert!(win.app.making_operator().is_none(), "Enter keeps the step");
    win.cmd_s();

    let step = saved_step(&folder, "forecast");
    assert_eq!(step["op"].as_str(), Some("statsforecast@1"));
    let with = &step["with"];
    assert_eq!(with["input"].as_str(), Some("build/sales.parquet"));
    assert_eq!(with["series"].as_str(), Some("shop"));
    assert_eq!(with["time"].as_str(), Some("month"));
    assert_eq!(with["value"].as_str(), Some("sales"));
    assert_eq!(with["horizon"].as_u64(), Some(3));
    assert_eq!(with["model"].as_str(), Some("seasonal_naive"));
    assert_eq!(with["out"].as_str(), Some(statsforecast::DEFAULT_OUT));
    let levels: Vec<Option<u64>> = with["levels"]
        .as_sequence()
        .expect("levels is a list")
        .iter()
        .map(serde_yaml::Value::as_u64)
        .collect();
    assert_eq!(levels, vec![Some(90)], "levels must be saved as integers");
}

#[test]
fn the_recommend_form_is_found_kept_and_saved() {
    let (_held, root) = isolate("recommend_form");
    let folder = root.join("data");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("ratings.csv");
    std::fs::write(&csv, RATINGS_CSV).expect("ratings.csv");
    let mut win = Window::over_csv(&csv, &root.join("history"));

    win.start_from_palette("Collaborative filtering");
    {
        let making = win.app.making_operator().expect("recommend form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "surprise@1");
        assert_eq!(making.draft.step_name, "recommend_items");
        assert_eq!(making.draft.with.len(), 1, "{:?}", making.draft.with);
        assert!(!making.can_keep(), "a form with no file or columns keeps");
    }
    assert_eq!(
        win.with_value("out"),
        Some(serde_json::json!(surprise::DEFAULT_OUT))
    );
    assert!(
        win.drew("Recommend items to users with Surprise"),
        "the form's header reads arc's title"
    );

    win.enter();
    assert!(win.app.making_operator().is_some());

    win.fill(&[
        ("ratings", serde_json::json!("build/ratings.parquet")),
        ("user", serde_json::json!("viewer")),
        ("item", serde_json::json!("film")),
        ("rating", serde_json::json!("stars")),
        ("algorithm", serde_json::json!("nmf")),
        ("top_n", serde_json::json!(5)),
    ]);
    assert!(
        win.app.making_operator().is_some_and(|m| m.can_keep()),
        "{:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );

    win.enter();
    assert!(win.app.making_operator().is_none(), "Enter keeps the step");
    win.cmd_s();

    let step = saved_step(&folder, "recommend_items");
    assert_eq!(step["op"].as_str(), Some("surprise@1"));
    let with = &step["with"];
    assert_eq!(with["ratings"].as_str(), Some("build/ratings.parquet"));
    assert_eq!(with["user"].as_str(), Some("viewer"));
    assert_eq!(with["item"].as_str(), Some("film"));
    assert_eq!(with["rating"].as_str(), Some("stars"));
    assert_eq!(with["algorithm"].as_str(), Some("nmf"));
    assert_eq!(with["top_n"].as_u64(), Some(5));
    assert_eq!(with["out"].as_str(), Some(surprise::DEFAULT_OUT));
}

#[test]
#[ignore = "needs `uv` and resolves statsforecast and Surprise from the network: \
            scripts/nightly-network.sh runs it"]
fn the_saved_forecast_and_recommend_steps_run_through_uv() {
    let uv = std::process::Command::new("uv").arg("--version").output();
    assert!(
        uv.is_ok_and(|out| out.status.success()),
        "this test runs the forecast and recommend steps for real, which needs `uv` on PATH: \
         install uv (https://docs.astral.sh/uv/) and run it again"
    );

    let (_held, root) = isolate("forecast_recommend_run");
    let folder = root.join("data");
    std::fs::create_dir_all(folder.join("build")).expect("build dir");
    let csv = folder.join("sales.csv");
    std::fs::write(&csv, SALES_CSV).expect("sales.csv");

    // Two years of months whose value is the month's number, so the season repeats; and three
    // films, of which each of six viewers has rated all but one.
    let at = |path: &str| folder.join(path).display().to_string();
    let conn = duckdb::Connection::open_in_memory().expect("duckdb");
    conn.execute_batch(&format!(
        "COPY (SELECT 'north' AS shop, (DATE '2023-01-01' + to_months(i::INTEGER))::DATE AS month, \
                      (i % 12) + 1 AS sales FROM range(24) t(i)) TO '{}' (FORMAT parquet);
         COPY (SELECT v AS viewer, 'film' || f AS film, 1 + (v + f) % 5 AS stars \
               FROM range(6) a(v), range(3) b(f) WHERE f <> v % 3) TO '{}' (FORMAT parquet);",
        at("build/sales.parquet"),
        at("build/ratings.parquet"),
    ))
    .expect("write the Parquet inputs");

    let mut win = Window::over_csv(&csv, &root.join("history"));

    win.start_from_palette("ARIMA");
    win.fill(&[
        ("input", serde_json::json!("build/sales.parquet")),
        ("series", serde_json::json!("shop")),
        ("time", serde_json::json!("month")),
        ("value", serde_json::json!("sales")),
        ("horizon", serde_json::json!(2)),
        ("model", serde_json::json!("seasonal_naive")),
        ("levels", serde_json::json!([90])),
    ]);
    win.enter();
    assert!(
        win.app.making_operator().is_none(),
        "the forecast step keeps: {:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );

    win.start_from_palette("Collaborative filtering");
    win.fill(&[
        ("ratings", serde_json::json!("build/ratings.parquet")),
        ("user", serde_json::json!("viewer")),
        ("item", serde_json::json!("film")),
        ("rating", serde_json::json!("stars")),
        ("factors", serde_json::json!(2)),
        ("top_n", serde_json::json!(1)),
    ]);
    win.enter();
    assert!(
        win.app.making_operator().is_none(),
        "the recommend step keeps: {:?}",
        win.app.making_operator().and_then(|m| m.first_fault())
    );
    win.cmd_s();
    assert_eq!(
        saved_step(&folder, "forecast")["op"].as_str(),
        Some("statsforecast@1")
    );
    assert_eq!(
        saved_step(&folder, "recommend_items")["op"].as_str(),
        Some("surprise@1")
    );

    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let forecast = at(statsforecast::DEFAULT_OUT);
    let top = at(surprise::DEFAULT_OUT);
    assert!(
        Path::new(&forecast).is_file() && Path::new(&top).is_file(),
        "the run wrote no forecast or recommendation file; said={:?}",
        win.app.operation_said()
    );
    let text = |sql: String| -> String {
        conn.query_row(&sql, [], |r| r.get(0))
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
    };
    // January and February 2025, each the value of the same month a year before, between the
    // bounds of the one level asked for.
    assert_eq!(
        text(format!(
            "SELECT string_agg(month::VARCHAR || '=' || forecast::INTEGER::VARCHAR, ',' ORDER BY month) \
             FROM read_parquet('{forecast}') WHERE lower_90 <= forecast AND forecast <= upper_90"
        )),
        "2025-01-01=1,2025-02-01=2"
    );
    // One film for each viewer, and it is the one they had not rated.
    assert_eq!(
        text(format!(
            "SELECT count(*)::VARCHAR || ' ' || count(*) FILTER (WHERE film = 'film' || (viewer % 3))::VARCHAR \
             FROM read_parquet('{top}') WHERE rank = 1"
        )),
        "6 6"
    );
}
