//! End-to-end window test for `stata_write@1`: palette discovery, default
//! destination, folder-bounded Browse…, Keep, Save, Run to a real Stata `.dta`
//! file, post-Run Inspector output summary with Reveal in Finder, and Edit step
//! in place.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::{use_own_preview_gate_on_this_thread, GridCursor};
use brightfield_shell::design::Mode;
use brightfield_shell::destination_picker;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::protocol::{SinkOutputTarget, COPY_URI, OFFLINE_VAR, REVEAL_IN_FINDER};
use brightfield_shell::run::Runner;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup};
use brightfield_workbench::RunState;

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(120);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-stata-{}", std::process::id()));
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

    fn show_inspector(&mut self) {
        if !self.last_text.iter().any(|(_, t)| t == "Columns")
            && !self.last_text.iter().any(|(_, t)| t == "STEP")
        {
            self.app.open_queue().ask_verb("toggle-inspector-rail");
            self.settle();
        }
        if self.last_text.iter().any(|(_, t)| t == "Columns") {
            if let Some(pos) = self.text_pos("Inspector") {
                self.click(pos);
            }
        }
    }
}

#[test]
fn stata_write_palette_browse_save_run_summary_and_edit() {
    let (_held, root) = isolate("stata_write_e2e");
    let folder = root.join("survey");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount,region\n1,10.5,north\n2,20.0,south\n").expect("orders.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner());
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // Start from the command palette via its registered verb/title.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Stata".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator().expect("stata_write form open");
        assert_eq!(making.draft.op_name, "stata_write");
        assert_eq!(making.draft.op_ref, "stata_write@1");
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
                .get("dest")
                .and_then(serde_json::Value::as_str),
            Some("exports/orders.dta")
        );
        assert_eq!(making.draft.step_name, "export_orders_stata");
    }

    // Folder-bounded Browse… refuses paths outside the Protocol folder and
    // omits remote storage.
    assert!(win.text_pos(destination_picker::BROWSE_REMOTE).is_none());
    let browse = win
        .text_pos(destination_picker::BROWSE)
        .expect("Browse button drawn");
    win.click(browse);
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let held_dir = win.app.held_protocol_dir().expect("Protocol dir");
    {
        let modal = win.app.destination_modal_mut().expect("destination modal");
        assert_eq!(modal.local_path(), "exports/orders.dta");
        modal.take_local_pick(&root.join("outside.dta"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)),
            Err(destination_picker::INSIDE_ONLY)
        );
        modal.take_local_pick(&held_dir.join("exports/survey_out.dta"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)).map(|d| d.path),
            Ok("exports/survey_out.dta".to_string())
        );
    }
    win.settle();
    let go = win
        .text_pos(destination_picker::CONTINUE)
        .expect("Continue button");
    win.click(go);
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        win.app
            .making_operator()
            .expect("form open")
            .draft
            .with
            .get("dest")
            .and_then(serde_json::Value::as_str),
        Some("exports/survey_out.dta")
    );

    // Keep and Save without writing exports/ yet.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(!folder.join("exports").exists());
    win.cmd_s();
    assert!(!folder.join("exports").exists());

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: stata_write@1") && manifest.contains("dest: exports/survey_out.dta"),
        "manifest must record stata_write@1:\n{manifest}"
    );

    // Run end-to-end and verify the real Stata .dta file on disk.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let dta_path = folder.join("exports/survey_out.dta");
    let bytes = std::fs::read(&dta_path).expect("Run must write exports/survey_out.dta");
    assert!(
        bytes.starts_with(b"<stata_dta>") && bytes.ends_with(b"</stata_dta>"),
        "expected Stata 118 .dta framing, len={}",
        bytes.len()
    );

    // Post-Run Inspector output summary reports the local .dta file + Reveal in Finder.
    win.app
        .protocol_model_mut()
        .select_step("export_orders_stata".to_string());
    win.settle();
    win.show_inspector();
    let summary = win
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary for stata_write")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/survey_out.dta".to_string(),
            full_path: dta_path.clone(),
            bytes: Some(bytes.len() as u64),
        }
    );
    assert!(win.text_pos(REVEAL_IN_FINDER).is_some());
    assert!(win.text_pos(COPY_URI).is_none());

    // Edit step in place to a new destination, verify StaleOwnEdit, and re-run.
    let ctx = win.ctx.clone();
    assert!(
        win.app
            .start_edit_operator_step("export_orders_stata", &ctx),
        "Edit step should open: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making.draft.with.insert(
            "dest".to_string(),
            serde_json::json!("exports/survey_v2.dta"),
        );
        making.revalidate();
    }
    win.settle();
    win.cmd_s();

    let updated = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("updated manifest");
    assert!(updated.contains("dest: exports/survey_v2.dta"), "{updated}");
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::StaleOwnEdit
    );

    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();
    let v2 = std::fs::read(folder.join("exports/survey_v2.dta")).expect("revised .dta written");
    assert!(v2.starts_with(b"<stata_dta>") && v2.ends_with(b"</stata_dta>"));
}

#[test]
fn stata_write_unrun_edit_stays_never_run_and_sequential_edits_preserve_stale_state() {
    let (_held, root) = isolate("stata_write_stale_edges");
    let folder = root.join("survey");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10.5\n2,20.0\n").expect("orders.csv");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner());
    win.app.chart_doc_mut().grid_cursor = Some(GridCursor { row: 0, col: 0 });
    win.settle();

    // Record step 1 without running the Protocol yet.
    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-stata-write", &ctx));
    win.wait_for_operator_form();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    win.cmd_s();

    // Editing an unrun operator step must leave it NeverRun (not StaleOwnEdit).
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .start_edit_operator_step("export_orders_stata", &ctx));
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        making
            .draft
            .with
            .insert("dest".to_string(), serde_json::json!("exports/first_a.dta"));
        making.revalidate();
    }
    win.settle();
    win.cmd_s();
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::NeverRun,
        "editing an unrun operator step must not mark it StaleOwnEdit"
    );
    assert_eq!(
        win.app
            .protocol_model()
            .step_stale_state("export_orders_stata"),
        None
    );

    // Record a second stata_write step, then Run both so both are Fresh.
    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-stata-write", &ctx));
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("second form open");
        making.draft.with.insert(
            "dest".to_string(),
            serde_json::json!("exports/second_a.dta"),
        );
        making.revalidate();
    }
    win.settle();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    win.cmd_s();

    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::Fresh
    );
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata_2"),
        RunState::Fresh
    );

    // Edit step 1 -> StaleOwnEdit, then edit step 2 -> BOTH stay StaleOwnEdit.
    let ctx = win.ctx.clone();
    assert!(win
        .app
        .start_edit_operator_step("export_orders_stata", &ctx));
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit 1 open");
        making
            .draft
            .with
            .insert("dest".to_string(), serde_json::json!("exports/first_b.dta"));
        making.revalidate();
    }
    win.settle();
    win.cmd_s();
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::StaleOwnEdit
    );

    let ctx = win.ctx.clone();
    assert!(win
        .app
        .start_edit_operator_step("export_orders_stata_2", &ctx));
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit 2 open");
        making.draft.with.insert(
            "dest".to_string(),
            serde_json::json!("exports/second_b.dta"),
        );
        making.revalidate();
    }
    win.settle();
    win.cmd_s();
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::StaleOwnEdit,
        "editing step 2 must preserve step 1's StaleOwnEdit marker"
    );
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata_2"),
        RunState::StaleOwnEdit
    );

    // Keeping a new draft step (triggers `lay_out_typed_steps` -> `open_for_reload`
    // over the same run_id) must preserve both edited operator steps as StaleOwnEdit.
    let ctx = win.ctx.clone();
    assert!(win.app.start_operator("op-stata-write", &ctx));
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("third form open");
        making.draft.with.insert(
            "dest".to_string(),
            serde_json::json!("exports/third_draft.dta"),
        );
        making.revalidate();
    }
    win.settle();
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(
        win.app.making_operator().is_none(),
        "third draft form must close after Enter"
    );
    assert!(
        win.app.protocol_model().is_typed("export_orders_stata_3"),
        "third draft step must be laid out on the Protocol model"
    );
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata"),
        RunState::StaleOwnEdit,
        "keeping a draft step must preserve operator StaleOwnEdit across open_for_reload"
    );
    assert_eq!(
        win.app
            .protocol_model()
            .step_run_state("export_orders_stata_2"),
        RunState::StaleOwnEdit,
        "keeping a draft step must preserve second operator StaleOwnEdit across open_for_reload"
    );
}
