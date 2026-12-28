//! End-to-end window test for `archive_create@1`: Protocol-scoped palette
//! discovery, folder-bounded Browse…, adding files, Keep, Save, Run to a real
//! `.zip` verified with `zip::ZipArchive`, post-Run Inspector summary with
//! Reveal in Finder, and Edit step in place to `.tar.gz` verified via `tar`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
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
        let root = std::env::temp_dir().join(format!("bf-op-archive-{}", std::process::id()));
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
fn archive_create_palette_browse_zip_run_summary_and_edit_to_tar_gz() {
    let (_held, root) = isolate("archive_create_e2e");
    let folder = root.join("release");
    std::fs::create_dir_all(&folder).expect("data dir");
    let csv = folder.join("orders.csv");
    std::fs::write(&csv, "id,amount\n1,10\n2,20\n").expect("orders.csv");
    std::fs::write(folder.join("notes.txt"), "release notes\n").expect("notes.txt");

    let boot = Boot::data_file(&csv.to_string_lossy()).expect("open orders.csv");
    let mut win = Window::over(boot, &root.join("history"), runner());

    // Start from the command palette (Protocol-scoped: needs no active table cursor).
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.settle();
    win.run(vec![egui::Event::Text("Pack an archive".to_string())]);
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.wait_for_operator_form();

    {
        let making = win.app.making_operator().expect("archive_create form open");
        assert_eq!(making.draft.op_name, "archive_create");
        assert_eq!(making.draft.op_ref, "archive_create@1");
        let default_dest = making
            .draft
            .with
            .get("dest")
            .and_then(serde_json::Value::as_str)
            .expect("default dest seeded");
        assert!(
            default_dest.starts_with("exports/") && default_dest.ends_with(".zip"),
            "got {default_dest}"
        );
    }

    // Folder-bounded Browse… refuses outside paths and picks exports/bundle.zip.
    assert!(win.text_pos(destination_picker::BROWSE_REMOTE).is_none());
    let browse = win
        .text_pos(destination_picker::BROWSE)
        .expect("Browse button");
    win.click(browse);
    assert_eq!(win.app.open_overlay(), Some("destination"));
    let held_dir = win.app.held_protocol_dir().expect("Protocol dir");
    {
        let modal = win.app.destination_modal_mut().expect("destination modal");
        modal.take_local_pick(&root.join("outside.zip"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)),
            Err(destination_picker::INSIDE_ONLY)
        );
        modal.take_local_pick(&held_dir.join("exports/bundle.zip"), Some(&held_dir));
        assert_eq!(
            modal.destination(Some(&held_dir)).map(|d| d.path),
            Ok("exports/bundle.zip".to_string())
        );
    }
    win.settle();
    let go = win
        .text_pos(destination_picker::CONTINUE)
        .expect("Continue button");
    win.click(go);
    assert_eq!(win.app.open_overlay(), None);

    // Picking `exports/bundle.zip` via Browse must automatically recompute
    // `step_name` from `archive_create`'s `name_rule` (`pack_bundle`).
    {
        let making = win.app.making_operator_mut().expect("form open");
        assert_eq!(making.draft.step_name, "pack_bundle");
        making.draft.with.insert(
            "files".to_string(),
            serde_json::json!(["orders.csv", "notes.txt"]),
        );
        making.revalidate();
    }
    win.settle();

    // Keep and Save without creating exports/ yet.
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert!(!folder.join("exports").exists());
    win.cmd_s();
    assert!(!folder.join("exports").exists());

    let manifest = std::fs::read_to_string(folder.join(arc::spec::MANIFEST_FILENAME))
        .expect("arcform.yaml written");
    assert!(
        manifest.contains("op: archive_create@1") && manifest.contains("dest: exports/bundle.zip"),
        "manifest must record archive_create@1:\n{manifest}"
    );

    // Run end-to-end and inspect the real .zip archive members.
    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let zip_path = folder.join("exports/bundle.zip");
    let file = std::fs::File::open(&zip_path).expect("Run must write exports/bundle.zip");
    let mut archive = zip::ZipArchive::new(file).expect("valid zip archive");
    let mut names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).expect("entry").name().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["notes.txt".to_string(), "orders.csv".to_string()]
    );
    let mut notes = String::new();
    archive
        .by_name("notes.txt")
        .expect("notes.txt in zip")
        .read_to_string(&mut notes)
        .expect("read notes.txt");
    assert_eq!(notes, "release notes\n");

    // Post-Run Inspector summary reports the local .zip + byte count + Reveal in Finder.
    win.app
        .protocol_model_mut()
        .select_step("pack_bundle".to_string());
    win.settle();
    win.show_inspector();
    let expected_bytes = std::fs::metadata(&zip_path).expect("metadata").len();
    let summary = win
        .app
        .inspected_sink_output()
        .expect("post-Run sink summary for archive_create")
        .clone();
    assert_eq!(
        summary.target,
        SinkOutputTarget::File {
            destination: "exports/bundle.zip".to_string(),
            full_path: zip_path.clone(),
            bytes: Some(expected_bytes),
        }
    );
    assert!(win.text_pos(REVEAL_IN_FINDER).is_some());
    assert!(win.text_pos(COPY_URI).is_none());

    // Edit step in place to `.tar.gz`, verify StaleOwnEdit, and run again.
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_edit_operator_step("pack_bundle", &ctx),
        "Edit step should open: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    {
        let making = win.app.making_operator_mut().expect("edit form open");
        assert_eq!(making.mode, OperatorFormMode::Edit);
        making.draft.with.insert(
            "dest".to_string(),
            serde_json::json!("exports/bundle.tar.gz"),
        );
        making.revalidate();
    }
    win.settle();
    win.cmd_s();
    assert_eq!(
        win.app.protocol_model().step_run_state("pack_bundle"),
        RunState::StaleOwnEdit
    );

    let ctx = win.ctx.clone();
    win.app.run_protocol(&ctx);
    win.wait_for_run();

    let tgz_path = folder.join("exports/bundle.tar.gz");
    assert!(tgz_path.is_file(), "Run must write exports/bundle.tar.gz");
    let tar_out = std::process::Command::new("tar")
        .args(["-tzf", &tgz_path.to_string_lossy()])
        .output()
        .expect("tar -tzf runs");
    assert!(tar_out.status.success(), "{tar_out:?}");
    let mut tar_members: Vec<String> = String::from_utf8_lossy(&tar_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    tar_members.sort();
    assert_eq!(
        tar_members,
        vec!["notes.txt".to_string(), "orders.csv".to_string()]
    );
}
