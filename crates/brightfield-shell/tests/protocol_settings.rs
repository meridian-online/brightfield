//! End-to-end window tests for what a Protocol file holds beside its steps'
//! work: **Step settings** on a saved step (its retry, time limit, conditions
//! and description, saved through arc with what the last run recorded of them)
//! and the **Run parameters** section, whose values every run is given.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::inspector::Section;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::step_settings::{SkipWhen, STEP_SETTINGS};
use brightfield_shell::window::{edit_waits_for_run, Boot, MeridianApp};
use brightfield_shell::{protocols_dir, run_params, startup, step_settings, trust};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const PATIENCE: Duration = Duration::from_secs(120);

/// A Protocol of two steps. `picked` holds the region its run was given, and
/// `broken` reads a table nothing makes, so it fails.
const MANIFEST: &str = "\
# hand-written: keep this comment
name: regions
engine: duckdb
params:
  region:
    default: north
steps:
  - name: picked
    sql: models/picked.sql
  # reads a table that is not there
  - name: broken
    sql: models/broken.sql
";

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[must_use = "the environment isolation guard must live for the whole test"]
fn isolate(test: &str) -> (MutexGuard<'static, ()>, PathBuf) {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    let held = ENV_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let root = ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        std::env::temp_dir().join(format!("bf-protocol-settings-{}", std::process::id()))
    });
    let root = root.join(test);
    let _ = std::fs::remove_dir_all(&root);
    for folder in ["config", "protocols", "history"] {
        std::fs::create_dir_all(root.join(folder)).expect("scratch folder");
    }
    std::env::set_var(startup::CONFIG_DIR_VAR, root.join("config"));
    std::env::set_var(protocols_dir::PROTOCOLS_DIR_VAR, root.join("protocols"));
    std::env::remove_var(OFFLINE_VAR);
    (held, root)
}

/// A trusted Protocol at `root/regions` whose file is `manifest`.
fn protocol(root: &Path, manifest: &str) -> PathBuf {
    let dir = root.join("regions");
    std::fs::create_dir_all(dir.join("models")).expect("models folder");
    std::fs::write(dir.join(arc::spec::MANIFEST_FILENAME), manifest).expect("manifest writes");
    for (name, sql) in [
        ("picked", "SELECT getenv('ARC_PARAM_REGION') AS region"),
        ("broken", "SELECT * FROM a_table_nothing_makes"),
    ] {
        std::fs::write(
            dir.join(format!("models/{name}.sql")),
            format!("CREATE OR REPLACE TABLE {name} AS {sql};\n"),
        )
        .expect("model writes");
    }
    trust::Store::current().trust(&dir).expect("trust dir");
    dir
}

/// [`MANIFEST`] without the step that fails.
fn working_manifest() -> String {
    let end = MANIFEST.find("  # reads a table").expect("the comment");
    MANIFEST[..end].to_string()
}

fn manifest_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).expect("manifest reads")
}

/// The regions the table `picked` holds in the Protocol's database.
fn region_made(dir: &Path) -> String {
    let db = arc::spec::protocol_db_path(dir).expect("db path");
    duckdb::Connection::open(db)
        .expect("db opens")
        .query_row("SELECT region FROM picked", [], |row| row.get(0))
        .expect("picked has a row")
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    texts: Vec<(egui::Pos2, String)>,
}

impl Window {
    /// A window holding the Protocol in `dir`.
    fn over(root: &Path, dir: &Path) -> Self {
        use_own_preview_gate_on_this_thread();
        let history = brightfield_protocol::HistoryStore::At(root.join("history"));
        let mut win = Self {
            app: MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(history)),
            ctx: egui::Context::default(),
            time: 0.0,
            texts: Vec::new(),
        };
        win.settle();
        let ctx = win.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        win.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        win.settle();
        win.wait_for_run();
        win
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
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
                egui::vec2(1440.0, 2400.0),
            )),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.texts.clear();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut self.texts);
        }
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    fn click(&mut self, at: egui::Pos2) {
        self.frame(crate::support::harness::click_at(at));
        self.settle();
    }

    fn drew(&self, needle: &str) -> bool {
        self.texts.iter().any(|(_, text)| text.contains(needle))
    }

    fn all_text(&self) -> Vec<&str> {
        self.texts.iter().map(|(_, text)| text.as_str()).collect()
    }

    fn click_text(&mut self, needle: &str) {
        let at = self
            .texts
            .iter()
            .rev()
            .find(|(_, text)| text == needle)
            .map(|(at, _)| *at + egui::vec2(12.0, 6.0))
            .unwrap_or_else(|| panic!("no {needle:?} was drawn: {:?}", self.all_text()));
        self.click(at);
    }

    /// Replace what the text field `id` holds with `text`, as a reader does:
    /// click it, select all and type.
    fn type_into(&mut self, id: egui::Id, text: &str) {
        let field = self
            .ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("the field is not drawn: {:?}", self.all_text()));
        self.click(field.rect.center());
        self.frame(vec![press(egui::Key::A, egui::Modifiers::COMMAND)]);
        self.frame(vec![if text.is_empty() {
            press(egui::Key::Backspace, egui::Modifiers::NONE)
        } else {
            egui::Event::Text(text.to_string())
        }]);
        self.settle();
    }

    fn wait_for_run(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while self.app.run_in_progress() {
            assert!(Instant::now() < deadline, "the run never finished");
            std::thread::sleep(Duration::from_millis(20));
            self.frame(Vec::new());
        }
        self.settle();
    }

    /// Press Run, wait for it to land and show its log.
    fn run_protocol(&mut self) {
        let ctx = self.ctx.clone();
        assert!(
            self.app.run_protocol(&ctx),
            "{:?}",
            self.app.operation_said()
        );
        self.wait_for_run();
        self.app.open_queue().ask_verb("open-run-log");
        self.settle();
    }

    /// Show the Inspector tab with `step` described in the Step section. A
    /// Protocol of one step opens with the rail closed.
    fn inspect(&mut self, step: &str) {
        if self.app.rail_is_collapsed(INSPECTOR_RAIL) {
            let chevron = self.app.rail_collapse_rect(INSPECTOR_RAIL);
            self.click(chevron.expect("the closed rail has a chevron").center());
        }
        self.app.protocol_model_mut().select_step(step.to_string());
        self.settle();
    }

    fn open_settings(&mut self, step: &str) {
        self.inspect(step);
        self.click_text(STEP_SETTINGS);
        let making = self.app.making_settings().expect("the form opens");
        assert_eq!(making.opened.step, step);
    }

    /// Secondary-click the spine row of `step`.
    fn open_menu_of(&mut self, step: &str) {
        let rows = self.app.spine_rows();
        let row = rows.iter().find(|row| row.matches_step(step));
        let pos = row.expect("the step has a row").rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![
            egui::Event::PointerMoved(pos),
            press(true),
            press(false),
        ]);
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.frame(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }
}

/// **A retry set on a step in the window is what the next run tries, and the
/// Step section says how many attempts that run took**: the form writes the
/// step's keys and nothing else, as one version.
#[test]
fn a_retry_set_on_a_step_shows_its_attempts_after_a_failed_run() {
    let (_held, root) = isolate("retry");
    let dir = protocol(&root, MANIFEST);
    let mut win = Window::over(&root, &dir);

    win.open_settings("broken");
    win.type_into(step_settings::field_id("attempts"), "3");
    win.type_into(step_settings::field_id("wait"), "0.01");
    win.type_into(step_settings::field_id("limit"), "60");
    win.cmd_s();
    assert!(
        win.app.making_settings().is_none(),
        "saved; said={:?}",
        win.app.operation_said()
    );
    let expected = MANIFEST.replace(
        "    sql: models/broken.sql\n",
        "    sql: models/broken.sql\n    retry:\n      max_attempts: 3\n      backoff_sec: 0.005\n    timeout_sec: 60\n",
    );
    assert_eq!(manifest_text(&dir), expected);
    assert!(win.drew("Tried up to 3 times"), "{:?}", win.all_text());
    assert!(win.drew("Stopped after 60 s"), "{:?}", win.all_text());

    win.run_protocol();
    win.inspect("broken");
    assert!(
        win.drew("Last run: attempt 3 of 3, which failed"),
        "{:?}",
        win.all_text()
    );
}

/// **Two runs of one Protocol with two values of a parameter**: each makes its
/// table from its own value, and each one's log names the value and that it was
/// set for the run. The value is never written to the Protocol file, and an
/// emptied field runs the default again.
#[test]
fn each_run_uses_and_names_the_parameter_value_it_was_given() {
    let (_held, root) = isolate("two_values");
    let manifest = working_manifest();
    let dir = protocol(&root, &manifest);
    let mut win = Window::over(&root, &dir);
    win.inspect("picked");
    assert!(
        win.app
            .inspector_sections()
            .contains(&(Section::RunParameters, true)),
        "{:?}",
        win.app.inspector_sections()
    );

    for (typed, region, said) in [
        ("south", "south", "region = south (set for this run)"),
        ("east", "east", "region = east (set for this run)"),
        ("", "north", "region = north (default)"),
    ] {
        win.type_into(run_params::field_id("region"), typed);
        win.run_protocol();
        assert_eq!(region_made(&dir), region);
        win.inspect("picked");
        assert!(win.drew(said), "{said:?}: {:?}", win.all_text());
        assert!(
            win.drew(&format!("The last run used {region}.")),
            "{:?}",
            win.all_text()
        );
    }
    assert_eq!(manifest_text(&dir), manifest);
}

/// **A Protocol that declares no parameters draws no Run parameters section.**
#[test]
fn a_protocol_with_no_parameters_has_no_section_for_them() {
    let (_held, root) = isolate("no_params");
    let manifest = working_manifest().replace("params:\n  region:\n    default: north\n", "");
    let dir = protocol(&root, &manifest);
    let mut win = Window::over(&root, &dir);
    win.inspect("picked");
    let drawn = win.app.inspector_sections();
    assert!(drawn.iter().any(|(s, _)| *s == Section::Step), "{drawn:?}");
    assert!(
        drawn.iter().all(|(s, _)| *s != Section::RunParameters),
        "{drawn:?}"
    );
}

/// **A step skipped for a condition set in the form says so.** The condition
/// holds from the second run on, since the file it names was just written.
#[test]
fn a_condition_set_on_a_step_skips_it_and_the_step_says_why() {
    let (_held, root) = isolate("skip");
    let dir = protocol(&root, &working_manifest());
    std::fs::write(dir.join("fresh.csv"), "a\n1\n").expect("file writes");
    let mut win = Window::over(&root, &dir);

    win.open_settings("picked");
    win.app
        .making_settings_mut()
        .expect("form open")
        .add_skip(SkipWhen::Recent {
            path: "fresh.csv".to_string(),
            period: "24h".to_string(),
        });
    win.settle();
    win.click_text("Save changes");
    assert!(
        win.app.making_settings().is_none(),
        "saved; said={:?}",
        win.app.operation_said()
    );
    assert!(
        win.drew("Skipped when fresh.csv changed in the last 24h"),
        "{:?}",
        win.all_text()
    );

    win.run_protocol();
    win.run_protocol();
    win.inspect("picked");
    assert!(
        win.drew("Last run: skipped, because its conditions for skipping held"),
        "{:?}",
        win.all_text()
    );
}

/// **Run saves an open settings form first and holds on a fault; Esc writes
/// nothing.** A press while a run is under way leaves the form open.
#[test]
fn run_saves_open_settings_first_and_escape_discards_them() {
    let (_held, root) = isolate("run_saves");
    let manifest = working_manifest();
    let dir = protocol(&root, &manifest);
    let mut win = Window::over(&root, &dir);
    let ctx = win.ctx.clone();

    win.open_settings("picked");
    win.type_into(step_settings::field_id("limit"), "9");
    win.frame(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    if win.app.making_settings().is_some() {
        // The first Esc leaves the field and the second closes the form.
        win.frame(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
        win.settle();
    }
    assert!(win.app.making_settings().is_none(), "Esc closes the form");
    assert_eq!(manifest_text(&dir), manifest, "Esc writes nothing");

    win.open_settings("picked");
    win.type_into(step_settings::field_id("limit"), "soon");
    assert!(!win.app.run_protocol(&ctx), "a fault holds the run");
    assert!(win.app.making_settings().is_some(), "the form stays open");
    assert_eq!(manifest_text(&dir), manifest);

    win.type_into(step_settings::field_id("limit"), "9");
    assert!(win.app.run_protocol(&ctx));
    assert!(
        win.app.making_settings().is_none(),
        "Run saved the settings"
    );
    let saved = manifest_text(&dir);
    assert!(saved.contains("    timeout_sec: 9\n"), "{saved}");

    // No frame is drawn since the run started, so it has not landed.
    assert!(win.app.run_in_progress());
    assert!(win.app.start_step_settings("picked", &ctx));
    win.app.making_settings_mut().expect("form open").limit = "8".to_string();
    assert!(win.app.run_protocol(&ctx), "the press is the run under way");
    assert_eq!(
        win.app.operation_said(),
        Some(edit_waits_for_run().as_str())
    );
    assert_eq!(
        manifest_text(&dir),
        saved,
        "nothing is written under the run"
    );
    win.wait_for_run();
}

/// **A save the file's size and time do not show is drawn all the same.** Two
/// saves inside one tick of the file system's clock leave the same time.
#[test]
fn a_saved_setting_of_the_same_length_is_drawn() {
    let (_held, root) = isolate("same_length");
    let manifest = working_manifest() + "    timeout_sec: 9\n";
    let dir = protocol(&root, &manifest);
    let mut win = Window::over(&root, &dir);
    let ctx = win.ctx.clone();
    win.open_settings("picked");
    let file = dir.join(arc::spec::MANIFEST_FILENAME);
    let before = std::fs::metadata(&file).and_then(|m| m.modified());
    win.app.making_settings_mut().expect("form open").limit = "8".to_string();
    assert!(win.app.save_step_settings(&ctx));
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_modified(before.expect("a time")))
        .expect("the time is put back");
    assert_eq!(manifest_text(&dir).len(), manifest.len());
    win.settle();
    assert!(win.drew("Stopped after 8 s"), "{:?}", win.all_text());
}

/// **A step's menu offers its settings only while the Protocol has a file.**
/// The inspector is closed here, so the words can only be the menu's.
#[test]
fn a_steps_menu_offers_settings_only_from_a_file() {
    let (_held, root) = isolate("menu");
    let dir = protocol(&root, &working_manifest());
    let mut win = Window::over(&root, &dir);
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));
    win.open_menu_of("picked");
    assert!(win.drew(STEP_SETTINGS), "{:?}", win.all_text());
    win.click_text(STEP_SETTINGS);
    assert!(win.app.making_settings().is_some(), "the menu opens it");
    let ctx = win.ctx.clone();
    win.app.drop_settings_form(&ctx);
    win.settle();
    assert!(win.app.rail_is_collapsed(INSPECTOR_RAIL));

    std::fs::remove_file(dir.join(arc::spec::MANIFEST_FILENAME)).expect("file removed");
    win.settle();
    win.open_menu_of("picked");
    assert!(!win.drew(STEP_SETTINGS), "{:?}", win.all_text());
}

/// **An untrusted Protocol's settings are read and not written.**
#[test]
fn step_settings_are_refused_on_a_protocol_that_is_not_trusted() {
    let (_held, root) = isolate("untrusted");
    let dir = protocol(&root, MANIFEST);
    trust::Store::current().revoke(&dir).expect("revoke");
    let mut win = Window::over(&root, &dir);
    let ctx = win.ctx.clone();
    assert!(!win.app.start_step_settings("broken", &ctx));
    assert!(win.app.making_settings().is_none());
    assert!(win
        .app
        .operation_said()
        .is_some_and(|said| said.contains("Trust this Protocol")));
}

/// **A two-line `command: |` precondition nobody edited stays byte for byte**:
/// saving an untouched form writes nothing, and changing only attempts saves
/// and runs without rewriting or refusing the block scalar.
#[test]
fn a_block_scalar_command_precondition_stays_byte_for_byte_when_untouched() {
    let (_held, root) = isolate("block_scalar_command");
    let block = concat!(
        "    preconditions:\n",
        "      - command: |\n",
        "          test -f missing_a\n",
        "          test -f missing_b\n",
    );
    let manifest = format!("{}{block}", working_manifest());
    let dir = protocol(&root, &manifest);
    let mut win = Window::over(&root, &dir);

    win.open_settings("picked");
    win.cmd_s();
    assert!(
        win.app.making_settings().is_none(),
        "untouched form closes; said={:?}",
        win.app.operation_said()
    );
    assert_eq!(manifest_text(&dir), manifest);

    win.open_settings("picked");
    win.type_into(step_settings::field_id("attempts"), "2");
    let ctx = win.ctx.clone();
    assert!(
        win.app.run_protocol(&ctx),
        "Run saves attempts without refusing the block scalar; said={:?}",
        win.app.operation_said()
    );
    assert!(win.app.making_settings().is_none());
    win.wait_for_run();

    let after = manifest_text(&dir);
    assert!(after.contains(block), "{after}");
    assert!(
        after.contains("    retry:\n      max_attempts: 2\n"),
        "{after}"
    );
}
