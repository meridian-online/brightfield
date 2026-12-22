//! End-to-end window tests for **Edit step** on a saved `op:` step: opened from
//! the Step section or a step row's menu in the spine, drawn by the shared
//! schema form with no built slot, saved in place by `arc operator update`
//! (comments, the description and other steps kept, a version recorded), and
//! discarded by Esc. A restricted Protocol draws it disabled and writes
//! nothing, and a Protocol holding an operator arc does not know refuses it
//! with that step's reason rather than asking for trust again.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::protocol::{SpineRole, StepValuesView, EDIT_STEP, OFFLINE_VAR};
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{edit_waits_for_run, Boot, MeridianApp};
use brightfield_shell::{operator_ui, protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const PATIENCE: Duration = Duration::from_secs(120);

/// The header comment every fixture copy carries, which a save must keep.
const HEADER: &str = "# hand-written: keep this comment";

/// The description the `project` step carries, which a save must keep.
const DESCRIPTION: &str = "Project the points to two dimensions";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-op-step-edit-{}", std::process::id()));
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

/// A copy of `tests/data/umap-step` at `root/<name>`, with a header comment
/// and a description on its `project` step, plus `extra` appended as more steps.
fn umap_protocol(root: &Path, name: &str, extra: &str) -> PathBuf {
    let dir = root.join(name);
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/umap-step");
    std::fs::create_dir_all(&dir).expect("protocol dir");
    crate::support::operations::copy_tree(&from, &dir);
    let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
    let text = std::fs::read_to_string(&manifest).expect("fixture manifest reads");
    let text = text.replace(
        "    op: umap_project@1\n",
        &format!("    op: umap_project@1\n    description: {DESCRIPTION}\n"),
    );
    std::fs::write(&manifest, format!("{HEADER}\n{text}{extra}")).expect("manifest writes");
    dir
}

fn manifest_text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).expect("manifest reads")
}

fn version_lines(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join(arc::spec::VERSIONS_FILENAME))
        .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0)
}

struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    texts: Vec<(egui::Pos2, String)>,
}

impl Window {
    fn empty(history: &Path) -> Self {
        use_own_preview_gate_on_this_thread();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    history.to_path_buf(),
                ))),
            ctx: egui::Context::default(),
            time: 0.0,
            texts: Vec::new(),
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
                egui::vec2(1440.0, 2400.0),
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
        self.texts = texts;
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn pointer(&mut self, at: egui::Pos2, button: egui::PointerButton) {
        let event = |pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::default(),
        };
        self.run(vec![
            egui::Event::PointerMoved(at),
            event(true),
            event(false),
        ]);
        self.settle();
    }

    fn click(&mut self, at: egui::Pos2) {
        self.pointer(at, egui::PointerButton::Primary);
    }

    /// Where the last drawn text reading exactly `needle` sits, a little in
    /// from its start so a click lands on its button.
    fn text_pos(&self, needle: &str) -> Option<egui::Pos2> {
        self.texts
            .iter()
            .rev()
            .find(|(_, text)| text == needle)
            .map(|(pos, _)| *pos + egui::vec2(12.0, 6.0))
    }

    fn click_text(&mut self, needle: &str) {
        let at = self.text_pos(needle).unwrap_or_else(|| {
            panic!(
                "no text {needle:?} was drawn: {:?}",
                self.texts.iter().map(|(_, t)| t).collect::<Vec<_>>()
            )
        });
        self.click(at);
    }

    fn open_protocol(&mut self, dir: &Path) {
        let ctx = self.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        self.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        self.settle();
    }

    fn expand_spine(&mut self) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.app.open_queue().ask_verb("cycle-spine-width");
            self.settle();
        }
    }

    fn step_row(&mut self, step: &str) -> egui::Rect {
        self.expand_spine();
        self.app
            .spine_rows()
            .iter()
            .find(|r| r.matches_step(step))
            .map(|r| r.rect)
            .unwrap_or_else(|| {
                panic!(
                    "no step row {step}: {:?}",
                    self.app
                        .spine_rows()
                        .iter()
                        .map(|r| format!("{:?} {} ({:?})", r.role, r.label, r.step))
                        .collect::<Vec<_>>()
                )
            })
    }

    /// Select what the step `step` makes, by a click on its merged 1:1 row or
    /// the first asset row under its standalone step row in the spine.
    fn select_made_by(&mut self, step: &str) {
        self.step_row(step);
        let rows = self.app.spine_rows().to_vec();
        let at = rows
            .iter()
            .position(|r| r.matches_step(step))
            .expect("step row drawn");
        let made = if rows[at].role == SpineRole::Asset {
            rows[at].rect
        } else {
            rows[at + 1..]
                .iter()
                .find(|r| r.role == SpineRole::Asset)
                .unwrap_or_else(|| panic!("no asset row under {step}"))
                .rect
        };
        self.click(made.center());
        assert_eq!(
            self.app
                .protocol_model()
                .selected_step()
                .map(String::as_str),
            Some(step),
            "the click selected what {step} makes"
        );
    }

    /// Draw frames until `done` holds, failing after [`PATIENCE`].
    fn wait_until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < PATIENCE,
                "{what} did not happen within {PATIENCE:?}; said={:?}",
                self.app.operation_said()
            );
            std::thread::sleep(Duration::from_millis(20));
            self.run(Vec::new());
        }
        self.settle();
    }

    fn wait_for_edit_form(&mut self) {
        self.wait_until("the Edit form opening", |w| {
            w.app.making_operator().is_some()
        });
    }

    /// Set `key` of the open form's `with:` to the whole number `value`, as
    /// typing it into its field does.
    fn set_number(&mut self, key: &str, value: i64) {
        let making = self.app.making_operator_mut().expect("form open");
        making
            .draft
            .with
            .insert(key.to_string(), serde_json::json!(value));
        making
            .number_buffers
            .insert(key.to_string(), value.to_string());
        making.revalidate();
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }
}

/// The value arc says the step `step` sets for `key`, once the Step section
/// has arc's answer.
fn step_value(win: &Window, key: &str) -> Option<serde_json::Value> {
    match win.app.protocol_doc().step_values.as_ref() {
        Some(StepValuesView::Ready(values)) => values
            .values
            .iter()
            .find(|v| v.key == key)
            .and_then(|v| v.set.clone()),
        _ => None,
    }
}

/// **Edit step in the Step section opens a saved `umap_project` step with no
/// built slot in Edit mode, and `⌘S` saves it in place**: the form holds the
/// manifest's `with:` and description with the name locked; the save goes
/// through arc, keeps the manifest's comment, the description and the other
/// step, records a version, closes the form, and the Step section reads the
/// new value from arc.
#[test]
fn edit_step_opens_a_saved_step_and_cmd_s_saves_it_in_place() {
    let (_held, root) = isolate("edit_and_save");
    // A step after `project` makes the newest table, which a reload alone
    // would select.
    let dir = umap_protocol(
        &root,
        "umap",
        "  - name: after\n    sql: models/after.sql\n",
    );
    std::fs::write(
        dir.join("models/after.sql"),
        "CREATE OR REPLACE TABLE after AS SELECT 1 AS x;\n",
    )
    .expect("after model writes");
    trust::Store::current().trust(&dir).expect("trust dir");
    let versions_before = version_lines(&dir);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    assert!(
        win.app.editable_protocol_dir().is_some(),
        "trusted and writable"
    );
    assert!(
        operator_ui::by_op_name("umap_project").is_none(),
        "umap_project has no built slot, so the form is arc's schema alone"
    );

    win.select_made_by("project");
    win.wait_until("Edit step being drawn", |w| w.text_pos(EDIT_STEP).is_some());
    win.click_text(EDIT_STEP);
    win.wait_for_edit_form();

    let making = win.app.making_operator().expect("form open");
    assert_eq!(making.mode, OperatorFormMode::Edit);
    assert!(making.slot.is_none());
    assert_eq!(making.draft.step_name, "project");
    assert!(making.step_name_locked(), "an edited step keeps its name");
    assert_eq!(making.draft.description, DESCRIPTION);
    assert_eq!(
        making.draft.with.get("metric"),
        Some(&serde_json::json!("cosine"))
    );
    assert_eq!(
        making.draft.with.get("columns"),
        Some(&serde_json::json!(["x", "y"]))
    );
    assert!(making.can_keep(), "the saved step is valid as it stands");

    win.set_number("neighbors", 12);
    win.cmd_s();

    assert!(
        win.app.making_operator().is_none(),
        "a save closes the form; said={:?}",
        win.app.operation_said()
    );
    let text = manifest_text(&dir);
    assert!(text.contains(HEADER), "the comment is kept:\n{text}");
    assert!(
        text.contains("neighbors: 12"),
        "the new value is written:\n{text}"
    );
    assert!(
        text.contains("metric: cosine"),
        "other values are kept:\n{text}"
    );
    assert!(
        text.contains(&format!("description: {DESCRIPTION}")),
        "an untouched description is kept:\n{text}"
    );
    assert!(
        text.contains("name: write_input"),
        "the other step is kept:\n{text}"
    );
    assert!(
        version_lines(&dir) > versions_before,
        "arc recorded a version of the edit"
    );

    assert_eq!(
        win.app.protocol_model().selected_step().map(String::as_str),
        Some("project"),
        "the edited step stays selected after the save"
    );
    win.wait_until("the Step section reading the new value", |w| {
        step_value(w, "neighbors") == Some(serde_json::json!(12))
    });
}

/// **Esc discards an edit**, closing the form and leaving the manifest as it
/// was; so does **Cancel**. A refused Edit step leaves an open edit alone,
/// and Edit step on the step already open keeps its unsaved change.
#[test]
fn esc_discards_an_edit_and_leaves_the_manifest_untouched() {
    let (_held, root) = isolate("edit_esc");
    let dir = umap_protocol(&root, "umap", "");
    trust::Store::current().trust(&dir).expect("trust dir");
    let before = manifest_text(&dir);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    let ctx = win.ctx.clone();
    assert!(win.app.start_edit_operator_step("project", &ctx));
    win.wait_for_edit_form();
    win.set_number("neighbors", 9);

    // A refused Edit step leaves the open edit as it was, and Edit step on the
    // step already open keeps its unsaved change.
    let neighbors = |w: &Window| {
        w.app
            .making_operator()
            .and_then(|m| m.draft.with.get("neighbors").cloned())
    };
    assert!(
        !win.app.start_edit_operator_step("write_input", &ctx),
        "a SQL step is not an operator step"
    );
    assert_eq!(neighbors(&win), Some(serde_json::json!(9)));
    assert!(win.app.start_edit_operator_step("project", &ctx));
    assert_eq!(neighbors(&win), Some(serde_json::json!(9)));

    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();
    assert!(win.app.making_operator().is_none(), "Esc closes the form");
    assert_eq!(manifest_text(&dir), before, "Esc writes nothing");

    assert!(win.app.start_edit_operator_step("project", &ctx));
    win.wait_for_edit_form();
    win.set_number("neighbors", 9);
    win.click_text("Cancel");
    assert!(
        win.app.making_operator().is_none(),
        "Cancel closes the form"
    );
    assert_eq!(manifest_text(&dir), before, "Cancel writes nothing");
}

/// **Run saves an open edit before it runs, and an edit that cannot be saved
/// holds the run**: a value the schema refuses leaves the form open with its
/// fault, writes nothing and starts no run. A press while a run is under way
/// leaves the edit open and unsaved, and Run in full saves it once the run
/// has landed.
#[test]
fn run_saves_a_valid_edit_first_and_refuses_an_invalid_one() {
    let (_held, root) = isolate("edit_run");
    let dir = umap_protocol(&root, "umap", "");
    trust::Store::current().trust(&dir).expect("trust dir");
    let before = manifest_text(&dir);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    let ctx = win.ctx.clone();
    assert!(win.app.start_edit_operator_step("project", &ctx));
    win.wait_for_edit_form();

    let making = win.app.making_operator_mut().expect("form open");
    making
        .draft
        .with
        .insert("metric".to_string(), serde_json::json!("not-a-metric"));
    making.revalidate();
    assert!(!making.can_keep(), "an unknown metric is a fault");
    win.settle();
    assert!(!win.app.run_protocol(&ctx), "an invalid edit holds the run");
    assert!(win.app.making_operator().is_some(), "the form stays open");
    assert!(win.app.operation_said().is_some(), "the fault is said");
    assert_eq!(manifest_text(&dir), before, "nothing is written");

    let making = win.app.making_operator_mut().expect("form open");
    making
        .draft
        .with
        .insert("metric".to_string(), serde_json::json!("euclidean"));
    making.revalidate();
    win.settle();
    // No frame is drawn between the run starting and the press below, so the
    // run cannot land in between: a finished run is taken by a frame.
    win.app.run_protocol(&ctx);
    assert!(
        win.app.making_operator().is_none(),
        "Run saved the edit; said={:?}",
        win.app.operation_said()
    );
    assert!(
        manifest_text(&dir).contains("metric: euclidean"),
        "the edit was saved before the run"
    );

    // A press while that run is under way leaves a new edit open and unsaved,
    // rather than rewriting the manifest under the run, and says so. arc's
    // description of the operator is held from the first edit, so the form
    // opens at once.
    assert!(
        win.app.run_in_progress(),
        "the run Run started is under way"
    );
    let during = manifest_text(&dir);
    assert!(win.app.start_edit_operator_step("project", &ctx));
    let making = win
        .app
        .making_operator_mut()
        .expect("the form opens at once");
    making
        .draft
        .with
        .insert("neighbors".to_string(), serde_json::json!(7));
    making
        .number_buffers
        .insert("neighbors".to_string(), "7".to_string());
    making.revalidate();
    assert!(win.app.run_protocol(&ctx), "the press is the run under way");
    assert!(win.app.run_in_full(&ctx), "Run in full is the same press");
    assert!(win.app.making_operator().is_some(), "the edit stays open");
    assert_eq!(
        win.app.operation_said(),
        Some(edit_waits_for_run().as_str())
    );
    assert_eq!(
        manifest_text(&dir),
        during,
        "nothing is written under the run"
    );

    let start = Instant::now();
    while win.app.run_in_progress() {
        assert!(start.elapsed() < PATIENCE, "the run did not finish");
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }

    // Once it has landed, Run in full saves the open edit before it runs.
    assert!(
        win.app.making_operator().is_some(),
        "the edit outlived the run"
    );
    win.app.run_in_full(&ctx);
    win.settle();
    assert!(
        win.app.making_operator().is_none(),
        "Run in full saved the edit; said={:?}",
        win.app.operation_said()
    );
    assert!(
        manifest_text(&dir).contains("neighbors: 7"),
        "Run in full wrote the edit before running"
    );
    let start = Instant::now();
    while win.app.run_in_progress() {
        assert!(start.elapsed() < PATIENCE, "the second run did not finish");
        std::thread::sleep(Duration::from_millis(25));
        win.run(Vec::new());
    }
}

/// **A write-nothing step is edited from its row's menu in the spine**:
/// `finetype_validate` makes no node to select, so the row's secondary-click
/// menu is the way to its form, and **Save changes** writes it in place.
#[test]
fn a_write_nothing_step_is_edited_from_its_spine_rows_menu() {
    let (_held, root) = isolate("edit_write_nothing");
    let dir = umap_protocol(
        &root,
        "umap",
        "  - name: validate\n    op: finetype_validate@1\n    with:\n      parquet: build/out.parquet\n      schema: schema.finetype.json\n",
    );
    trust::Store::current().trust(&dir).expect("trust dir");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    let row = win.step_row("validate");
    win.pointer(row.center(), egui::PointerButton::Secondary);
    win.click_text(EDIT_STEP);
    win.wait_for_edit_form();

    let making = win.app.making_operator().expect("form open");
    assert_eq!(making.mode, OperatorFormMode::Edit);
    assert_eq!(making.draft.step_name, "validate");
    assert_eq!(
        making.draft.with.get("schema"),
        Some(&serde_json::json!("schema.finetype.json"))
    );

    let making = win.app.making_operator_mut().expect("form open");
    making.draft.with.insert(
        "schema".to_string(),
        serde_json::json!("contracts/out.finetype.json"),
    );
    making.revalidate();
    win.settle();
    win.click_text("Save changes");

    assert!(
        win.app.making_operator().is_none(),
        "Save changes closes the form; said={:?}",
        win.app.operation_said()
    );
    let text = manifest_text(&dir);
    assert!(
        text.contains("schema: contracts/out.finetype.json"),
        "the new schema path is written:\n{text}"
    );
    assert!(text.contains(HEADER), "the comment is kept:\n{text}");
}

/// **A publish-drawer gate step (`finetype_validate` attached to an exported
/// dataset) is also edited from its Spine drawer-step row's secondary-click
/// menu**.
#[test]
fn a_publish_drawer_gate_step_is_edited_from_its_spine_rows_menu() {
    let (_held, root) = isolate("edit_publish_drawer_gate");
    let dir = umap_protocol(
        &root,
        "umap",
        concat!(
            "  - name: export_out\n",
            "    op: parquet_export@1\n",
            "    with:\n",
            "      input: projected\n",
            "      dest: build/published.parquet\n",
            "  - name: validate\n",
            "    op: finetype_validate@1\n",
            "    with:\n",
            "      parquet: build/published.parquet\n",
            "      schema: schema.finetype.json\n",
        ),
    );
    trust::Store::current().trust(&dir).expect("trust dir");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    let drawer = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::PlumbingDrawer)
        .expect("exported dataset carries a collapsed publish-gates drawer")
        .rect;
    win.click(drawer.center());

    let gate_row = win
        .app
        .spine_rows()
        .iter()
        .find(|r| r.role == SpineRole::DrawerStep && r.matches_step("validate"))
        .expect("validate step appears as a DrawerStep inside the open publish drawer")
        .rect;
    win.pointer(gate_row.center(), egui::PointerButton::Secondary);
    win.click_text(EDIT_STEP);
    win.wait_for_edit_form();

    let making = win.app.making_operator().expect("form open");
    assert_eq!(making.mode, OperatorFormMode::Edit);
    assert_eq!(making.draft.step_name, "validate");

    let making = win.app.making_operator_mut().expect("form open");
    making.draft.with.insert(
        "schema".to_string(),
        serde_json::json!("contracts/out.finetype.json"),
    );
    making.revalidate();
    win.settle();
    win.click_text("Save changes");

    assert!(
        win.app.making_operator().is_none(),
        "Save changes closes the form; said={:?}",
        win.app.operation_said()
    );
    let text = manifest_text(&dir);
    assert!(
        text.contains("schema: contracts/out.finetype.json"),
        "the new schema path is written:\n{text}"
    );
}

/// **An untrusted Protocol draws Edit step disabled, saying why, and writes
/// nothing**; asked anyway, it refuses with the same sentence.
#[test]
fn an_untrusted_protocol_draws_edit_step_disabled_and_writes_nothing() {
    let (_held, root) = isolate("edit_untrusted");
    let dir = umap_protocol(&root, "umap", "");
    let before = manifest_text(&dir);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    assert!(
        win.app.restricted().is_some(),
        "an untrusted Protocol opens restricted"
    );
    let refusal = win
        .app
        .edit_step_refusal()
        .expect("Edit step is unavailable on an untrusted Protocol");
    assert_eq!(
        win.app.protocol_doc().edit_step_refusal.as_deref(),
        Some(refusal.as_str()),
        "the panes are handed the refusal"
    );

    let ctx = win.ctx.clone();
    assert!(!win.app.start_edit_operator_step("project", &ctx));
    win.settle();
    assert!(win.app.making_operator().is_none());
    assert_eq!(win.app.operation_said(), Some(refusal.as_str()));
    assert_eq!(
        manifest_text(&dir),
        before,
        "an untrusted manifest is never written"
    );
}

/// **A step whose operator arc does not know is refused calmly**: such a
/// Protocol is held read-only as one with a step this edition cannot run, so
/// Edit step says that rather than asking for trust it already has; no form
/// opens, nothing panics, and the manifest is left as it was.
#[test]
fn an_unknown_operator_is_refused_calmly() {
    let (_held, root) = isolate("edit_unknown");
    let dir = umap_protocol(
        &root,
        "umap",
        "  - name: later\n    op: future_op@1\n    with:\n      input: build/out.parquet\n",
    );
    trust::Store::current().trust(&dir).expect("trust dir");
    let before = manifest_text(&dir);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&dir);
    let ctx = win.ctx.clone();
    win.app.start_edit_operator_step("later", &ctx);
    win.wait_until("a refusal naming the unknown step", |w| {
        w.app.operation_said().is_some_and(|said| {
            (said.contains("future_op") || said.contains("later")) && !said.starts_with("Reading")
        })
    });
    assert!(
        !win.app
            .operation_said()
            .is_some_and(|said| said.starts_with("Trust this Protocol")),
        "a trusted Protocol is not asked to be trusted again"
    );
    assert!(win.app.making_operator().is_none(), "no form opens");
    assert_eq!(manifest_text(&dir), before);

    // The write-nothing step's row carries the step menu and its mark; hovering
    // it still says the mark's words.
    let marks = win
        .app
        .protocol_model()
        .spine()
        .into_iter()
        .find(|r| r.step_id() == Some("later"))
        .map(|r| r.marks)
        .unwrap_or_default();
    let first = marks
        .first()
        .cloned()
        .expect("the unknown operator's step is marked");
    let row = win.step_row("later");
    // A tooltip waits for the pointer to rest, so it moves once and then stays.
    win.run(vec![egui::Event::PointerMoved(row.center())]);
    for _ in 0..6 {
        win.run(Vec::new());
    }
    assert!(
        win.texts.iter().any(|(_, text)| text.contains(&first)),
        "hovering the row shows its mark's words {first:?}"
    );
}
