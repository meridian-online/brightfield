//! End-to-end window tests for the operator slots that open files DuckDB does
//! not read by itself: `statistics_read@1`, `pdf_read@1`, `evtx_read@1` and
//! `archive_extract@1`. Each is found in the palette by its long name, filled
//! by typing into the shared schema form, kept with Cmd+Enter, saved, read
//! back from the manifest and run with the real `arc run`, and what it made is
//! read from the Protocol's database or folder.
//!
//! The files they read are in `tests/data/readers/`, whose README says where
//! each came from.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::{field_id, OperatorFormMode};
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};

use crate::support::agent_protocol;
use crate::support::harness::{press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-readers-{}", std::process::id()));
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

/// A folder holding `sites.csv`, the data file the window opens, and a copy of
/// the reader fixture `fixture` under `raw/`.
fn folder_with(root: &Path, fixture: &str) -> PathBuf {
    let folder = root.join("data");
    std::fs::create_dir_all(folder.join("raw")).expect("raw dir");
    std::fs::write(folder.join("sites.csv"), "site,n\nHobart,3\nPerth,5\n").expect("sites.csv");
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/readers")
        .join(fixture);
    std::fs::copy(&from, folder.join("raw").join(fixture))
        .unwrap_or_else(|e| panic!("copy {}: {e}", from.display()));
    folder
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
}

impl Window {
    /// The window over the data file `sites.csv` in `folder`.
    fn over(folder: &Path, history: &Path, runner: Runner) -> Self {
        use_own_preview_gate_on_this_thread();
        let boot =
            Boot::data_file(&folder.join("sites.csv").to_string_lossy()).expect("open sites.csv");
        let app = MeridianApp::headless_with_layout(boot, default_layout(), Mode::Light)
            .running_with(Some(runner))
            .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                history.to_path_buf(),
            )));
        let mut win = Self {
            app,
            ctx: egui::Context::default(),
            time: 0.0,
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
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    /// Open the palette, type `query` and take its first row, then wait for
    /// the operator form arc's description opens.
    fn start_from_palette(&mut self, query: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(query.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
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

    /// Put the keyboard in the form's `key` field and type `text` at its end.
    fn type_into(&mut self, key: &str, text: &str) {
        self.ctx.memory_mut(|m| m.request_focus(field_id(key)));
        self.run(Vec::new());
        self.run(vec![egui::Event::Text(text.to_string())]);
        self.settle();
    }

    /// The string the open form's draft holds at `key`.
    fn with(&self, key: &str) -> Option<String> {
        self.app
            .making_operator()
            .expect("operator form open")
            .draft
            .with
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    }

    fn step_name(&self) -> String {
        self.app
            .making_operator()
            .expect("operator form open")
            .draft
            .step_name
            .clone()
    }

    /// Keep the open form with Cmd+Enter and save the Protocol with Cmd+S.
    fn keep_and_save(&mut self) {
        {
            let making = self.app.making_operator().expect("operator form open");
            assert!(
                making.can_keep(),
                "the filled form must pass arc's check: {:?}",
                making.first_fault()
            );
        }
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        self.settle();
        assert!(
            self.app.making_operator().is_none(),
            "Cmd+Enter must keep the step and close the form; said={:?}",
            self.app.operation_said()
        );
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn run_protocol(&mut self) {
        let ctx = self.ctx.clone();
        assert!(
            self.app.run_protocol(&ctx),
            "the run must start; said={:?}",
            self.app.operation_said()
        );
        let start = Instant::now();
        while self.app.run_in_progress() || self.app.secret_work_pending() {
            assert!(
                start.elapsed() < RUN_PATIENCE,
                "protocol run did not finish within {RUN_PATIENCE:?}"
            );
            std::thread::sleep(Duration::from_millis(25));
            self.run(Vec::new());
        }
        self.settle();
    }
}

/// The name and `with:` block of the one `op_ref` step the manifest saved in
/// `folder` holds.
fn saved_step(folder: &Path, op_ref: &str) -> (String, serde_json::Value) {
    let text = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written by Cmd+S");
    let manifest = brightfield_protocol::parse_manifest_str(&text)
        .unwrap_or_else(|e| panic!("the saved manifest must parse: {e}\n{text}"));
    let steps: Vec<_> = manifest
        .top_level_steps()
        .iter()
        .filter(|step| step.op.as_deref() == Some(op_ref))
        .collect();
    assert_eq!(steps.len(), 1, "one `op: {op_ref}` step in:\n{text}");
    let with = steps[0]
        .with
        .clone()
        .and_then(|yaml| serde_json::to_value(yaml).ok())
        .unwrap_or_else(|| panic!("{op_ref} step has a `with:` block in:\n{text}"));
    (steps[0].name.clone(), with)
}

/// One line of the Protocol's database: the first row `sql` gives, its values
/// as text.
fn query_row(folder: &Path, sql: &str) -> Vec<String> {
    let manifest = arc::spec::Manifest::load(folder).expect("manifest loads");
    let db = manifest.db_path(folder).expect("manifest db_path");
    assert!(db.is_file(), "expected DuckDB at {}", db.display());
    let conn = duckdb::Connection::open(&db).expect("open protocol duckdb");
    let mut stmt = conn.prepare(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut rows = stmt.query([]).unwrap_or_else(|e| panic!("{sql}: {e}"));
    let row = rows
        .next()
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .unwrap_or_else(|| panic!("{sql} gave no row"));
    let mut out = Vec::new();
    let mut col: usize = 0;
    while let Ok(value) = row.get::<_, String>(col) {
        out.push(value);
        col += 1;
    }
    out
}

/// Start `op_name` from the palette, type `path` and check the fresh form and
/// what follows the path, then keep, save and run. Returns the folder.
fn read_a_file(
    test: &str,
    op_name: &str,
    fixture: &str,
    default_output: &str,
    fallback_step: &str,
    table: &str,
) -> (MutexGuard<'static, ()>, PathBuf) {
    let (held, root) = isolate(test);
    let folder = folder_with(&root, fixture);
    let mut win = Window::over(&folder, &root.join("history"), runner());
    let op_ref = format!("{op_name}@1");

    win.start_from_palette(op_name);
    {
        let making = win.app.making_operator().expect("operator form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, op_ref);
        assert!(!making.can_keep(), "a form with no file is not kept");
    }
    assert_eq!(win.with("path"), None);
    assert_eq!(win.with("output").as_deref(), Some(default_output));
    assert_eq!(win.step_name(), fallback_step);

    let path = format!("raw/{fixture}");
    win.type_into("path", &path);
    assert_eq!(win.with("path").as_deref(), Some(path.as_str()));
    assert_eq!(
        win.with("output").as_deref(),
        Some(table),
        "output follows the file's stem"
    );
    assert_eq!(win.step_name(), format!("read_{table}"));

    win.keep_and_save();
    let (step, with) = saved_step(&folder, &op_ref);
    assert_eq!(step, format!("read_{table}"));
    assert_eq!(with["path"], serde_json::json!(path));
    assert_eq!(with["output"], serde_json::json!(table));

    win.run_protocol();
    (held, folder)
}

#[test]
fn statistics_read_from_the_palette_loads_a_sas_file() {
    let (_held, folder) = read_a_file(
        "statistics_read",
        "statistics_read",
        "airline.sas7bdat",
        "statistics",
        "read_statistics",
        "airline",
    );
    assert_eq!(
        query_row(
            &folder,
            "SELECT count(*)::VARCHAR, min(YEAR)::INT::VARCHAR, max(YEAR)::INT::VARCHAR \
             FROM airline"
        ),
        ["32", "1948", "1979"]
    );
}

#[test]
fn pdf_read_from_the_palette_loads_a_row_for_each_page() {
    let (_held, folder) = read_a_file(
        "pdf_read",
        "pdf_read",
        "report.pdf",
        "pdf_pages",
        "read_pdf",
        "report",
    );
    assert_eq!(
        query_row(
            &folder,
            "SELECT count(*)::VARCHAR, max(page_count)::VARCHAR, \
             count(*) FILTER (text LIKE 'Rainfall report%')::VARCHAR FROM report"
        ),
        ["3", "3", "1"]
    );
}

#[test]
fn evtx_read_from_the_palette_loads_a_row_for_each_event() {
    let (_held, folder) = read_a_file(
        "evtx_read",
        "evtx_read",
        "new-user-security.evtx",
        "events",
        "read_event_log",
        "new_user_security",
    );
    assert_eq!(
        query_row(
            &folder,
            "SELECT count(*)::VARCHAR, count(DISTINCT record_id)::VARCHAR, \
             count(event_id)::VARCHAR FROM new_user_security"
        ),
        ["4", "4", "4"]
    );
}

#[test]
fn an_output_the_reader_typed_is_left_alone_by_a_later_path() {
    let (_held, root) = isolate("typed_output");
    let folder = folder_with(&root, "report.pdf");
    let mut win = Window::over(&folder, &root.join("history"), runner());

    win.start_from_palette("pdf_read");
    assert_eq!(win.with("output").as_deref(), Some("pdf_pages"));

    // The output follows the path as it is typed, a piece at a time.
    win.type_into("path", "raw/rep");
    assert_eq!(win.with("output").as_deref(), Some("rep"));
    win.type_into("path", "ort.pdf");
    assert_eq!(win.with("path").as_deref(), Some("raw/report.pdf"));
    assert_eq!(win.with("output").as_deref(), Some("report"));

    // A typed name stays, while the step's own name still follows the path.
    win.type_into("output", "_pages");
    assert_eq!(win.with("output").as_deref(), Some("report_pages"));
    win.type_into("path", ".bak");
    assert_eq!(win.with("path").as_deref(), Some("raw/report.pdf.bak"));
    assert_eq!(
        win.with("output").as_deref(),
        Some("report_pages"),
        "a later path edit must not rename a table the reader named"
    );
    assert_eq!(win.step_name(), "read_report_pdf");
}

#[test]
fn archive_extract_from_the_palette_unpacks_the_matching_files() {
    let (_held, root) = isolate("archive_extract");
    let folder = folder_with(&root, "sites.tar.gz");
    let mut win = Window::over(&folder, &root.join("history"), runner());

    win.start_from_palette("archive_extract");
    {
        let making = win.app.making_operator().expect("operator form open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "archive_extract@1");
        assert!(!making.can_keep(), "a form with no archive is not kept");
    }
    assert_eq!(win.with("dest").as_deref(), Some("raw/"));
    assert_eq!(win.step_name(), "unpack_archive");

    win.type_into("archive", "raw/sites.tar.gz");
    assert_eq!(win.with("archive").as_deref(), Some("raw/sites.tar.gz"));
    assert_eq!(win.step_name(), "unpack_sites");
    assert!(
        !win.app
            .making_operator()
            .expect("operator form open")
            .can_keep(),
        "arc asks which members to extract before the step is kept"
    );
    win.type_into("pattern", "\\.csv$");
    assert_eq!(win.with("pattern").as_deref(), Some("\\.csv$"));

    win.keep_and_save();
    let (step, with) = saved_step(&folder, "archive_extract@1");
    assert_eq!(step, "unpack_sites");
    assert_eq!(with["archive"], serde_json::json!("raw/sites.tar.gz"));
    assert_eq!(with["pattern"], serde_json::json!("\\.csv$"));
    assert_eq!(with["dest"], serde_json::json!("raw/"));

    win.run_protocol();
    assert_eq!(
        std::fs::read_to_string(folder.join("raw/sites/perth.csv")).expect("perth.csv extracted"),
        "site,n\nPerth,5\n"
    );
    assert!(folder.join("raw/sites/hobart.csv").is_file());
    assert!(
        !folder.join("raw/notes.txt").exists(),
        "a member the pattern does not match stays in the archive"
    );
}
