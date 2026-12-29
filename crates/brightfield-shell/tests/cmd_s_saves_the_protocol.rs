//! Cmd+S saves the Protocol from anywhere in the window: with nothing holding the keys, with the
//! grid, the navigator or the inspector focused, and while a text field other than the YAML editor
//! holds the keyboard. In the YAML editor it saves the editor's buffer first, then the Protocol. A
//! save into a one-source Protocol shows the recorded step on the spine, and the next run's record
//! is taken onto the ledger strip.
//!
//! Every window is headless, with the `brightfield-shell` binary cargo built as its runner, and the
//! config directory, the Protocols folder and arc's directories point at a scratch folder of this
//! file's, so nothing is written under the home directory.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use crate::support::harness::{button as button_at, collect_text, command, press};
use brightfield_shell::design::Mode;
use brightfield_shell::open_queue::OpenRequest;
use brightfield_shell::run::Runner;
use brightfield_shell::window::{Boot, MeridianApp, UNSAVED_MARK};
use brightfield_workbench::arrangement::{INSPECTOR_RAIL, LEDGER_RAIL};
use brightfield_workbench::PaneKey;

/// The condition every test keeps on the grid, and the word the step arc records for it carries.
const CONDITION: &str = "house_age > 28";
const FILTER_STEP_SUFFIX: &str = "_filtered_by_house_age";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("bf-cmd-s-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["config", "history", "db", "protocols", "input"] {
            std::fs::create_dir_all(root.join(sub)).expect("a scratch folder");
        }
        // Set once, before any test in this file reads them, and never changed.
        std::env::set_var(
            brightfield_shell::startup::CONFIG_DIR_VAR,
            root.join("config"),
        );
        std::env::set_var(
            brightfield_shell::protocols_dir::PROTOCOLS_DIR_VAR,
            root.join("protocols"),
        );
        std::env::set_var("ARCFORM_HISTORY_DIR", root.join("history"));
        std::env::set_var("ARCFORM_DB_DIR", root.join("db"));
        root
    })
}

/// A copy of the committed California Housing sample, named `<name>.csv`, in a folder of its own.
fn housing_copy(name: &str) -> PathBuf {
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).expect("an input folder");
    let csv = dir.join(format!("{name}.csv"));
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        &csv,
    )
    .expect("the housing sample copies");
    csv
}

/// One headless window holding the one-source Protocol made of a copy of the housing sample.
struct Window {
    app: MeridianApp,
    ctx: egui::Context,
    name: String,
    time: f64,
    /// Whether the window asked its host to close it.
    closed: bool,
}

impl Window {
    /// The window, with the Protocol named `name` opened on it through the open queue.
    fn opened(name: &str) -> Self {
        scratch();
        let csv = housing_copy(name);
        let mut win = Self {
            app: MeridianApp::headless(Boot::empty(), Mode::Light)
                .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
            ctx: egui::Context::default(),
            name: name.to_owned(),
            time: 0.0,
            closed: false,
        };
        win.app.open_queue().push(OpenRequest::Path(csv));
        win.settle();
        assert_eq!(
            win.app.own_protocol().map(|p| p.dir.clone()),
            Some(win.dir()),
            "the window holds the Protocol it made: {}",
            win.said()
        );
        win
    }

    fn dir(&self) -> PathBuf {
        scratch().join("protocols").join(&self.name)
    }

    fn manifest(&self) -> String {
        std::fs::read_to_string(self.dir().join("arcform.yaml")).expect("the manifest reads")
    }

    fn filter_step(&self) -> String {
        format!("{}{FILTER_STEP_SUFFIX}", self.name)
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
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.time),
            modifiers,
            events,
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.closed |= out
            .viewport_output
            .values()
            .any(|v| v.commands.contains(&egui::ViewportCommand::Close));
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.run(Vec::new());
        }
    }

    /// Raise a close request, as the window's close button does, then let the window settle.
    fn close_request(&mut self) {
        self.time += 1.0;
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.time),
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let _ = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        self.settle();
    }

    /// Press Cmd+S, as one frame, then let the window settle.
    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, command())]);
        self.settle();
    }

    fn click(&mut self, at: egui::Pos2) {
        self.run(vec![
            egui::Event::PointerMoved(at),
            button_at(at, true),
            button_at(at, false),
        ]);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.run(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    /// Keep a filter on the grid, unsaved.
    fn keep_filter(&mut self) {
        self.app
            .chart_doc_mut()
            .apply_grid_view(brightfield_engine::RowsView {
                condition: Some(CONDITION.to_owned()),
                order: None,
            });
        self.settle();
        assert!(
            self.app.title().contains(UNSAVED_MARK),
            "the kept filter marks the title unsaved: {}",
            self.app.title()
        );
        assert!(
            !self.manifest().contains(&self.filter_step()),
            "the filter is a draft until Cmd+S"
        );
    }

    /// Assert the filter was recorded into the Protocol and the title lost its mark.
    fn assert_saved(&self, from: &str) {
        let manifest = self.manifest();
        assert!(
            manifest.contains(&self.filter_step()),
            "Cmd+S {from} recorded the filter: {manifest}; {}",
            self.said()
        );
        assert!(
            !self.app.title().contains(UNSAVED_MARK),
            "Cmd+S {from} took the unsaved mark off the title: {}",
            self.app.title()
        );
        self.assert_nothing_under_panels(from);
    }

    /// Assert a Save wrote nothing under `panels/`, which holds only what an agent or an earlier
    /// Brightfield wrote.
    fn assert_nothing_under_panels(&self, from: &str) {
        assert!(
            !self.dir().join("panels").exists(),
            "Cmd+S {from} wrote under panels/: {:?}",
            std::fs::read_dir(self.dir().join("panels"))
                .map(|e| e.flatten().map(|e| e.path()).collect::<Vec<_>>())
        );
    }

    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Open the YAML editor on the ledger rail, focus it, and click into its text, leaving the
    /// caret at the start of a line.
    fn click_into_the_editor(&mut self) {
        crate::support::harness::open_console_tab(
            self,
            crate::support::harness::ConsoleTab::Editor,
            |w| &w.app,
            |w, e| w.run(e),
        );
        assert!(
            self.app
                .focus_pane(PaneKey::new(brightfield_shell::editor::EDITOR)),
            "the editor pane is in the window"
        );
        self.settle();
        let rail = self
            .app
            .region_rect(LEDGER_RAIL)
            .expect("the ledger rail drew open");
        let body_top = rail.top() + brightfield_workbench::chrome::rail_selector_height();
        // Past the gutter's line numbers, which no click reaches a widget through.
        self.click(egui::pos2(rail.left() + 150.0, body_top + 32.0));
        assert!(
            self.ctx.memory(|m| m.focused()).is_some(),
            "the click gave the editor's text the keyboard"
        );
        // To the start of the line the click landed on: a comment typed there stands on a
        // line of its own, where one typed mid-line would cut a line of the chart in two and
        // could leave text that is no chart, by where the editor happens to be drawn.
        self.run(vec![press(egui::Key::Home, egui::Modifiers::NONE)]);
        self.settle();
    }
}

/// Which of the two saves a test presses in the inspector rail.
const SAVE_FILE: &str = "Save file";
const SAVE_PROTOCOL: &str = "Save Protocol";

impl Window {
    /// Take the keyboard from whatever text field holds it, leaving the pane focused.
    fn leave_the_text(&mut self) {
        self.ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        self.settle();
    }

    /// Where `label` is drawn in the inspector rail, if it is.
    fn in_the_inspector(&mut self, label: &str) -> Option<egui::Pos2> {
        let rail = self.app.region_rect(INSPECTOR_RAIL)?;
        self.time += 1.0;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            time: Some(self.time),
            ..Default::default()
        };
        let out = self.ctx.run_ui(raw, |ui| self.app.draw(ui));
        let mut text = Vec::new();
        for clipped in &out.shapes {
            collect_text(&clipped.shape, &mut text);
        }
        text.into_iter()
            .find(|(at, said)| said == label && rail.contains(*at))
            .map(|(at, _)| at + egui::vec2(4.0, 4.0))
    }

    /// Turn the right rail to the Inspector, open, and click the button named `label` in it.
    fn click_in_the_inspector(&mut self, label: &str) {
        self.app
            .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
        self.settle();
        if self.in_the_inspector(label).is_none() {
            self.app.open_queue().ask_verb("toggle-inspector");
            self.settle();
        }
        let at = self
            .in_the_inspector(label)
            .unwrap_or_else(|| panic!("the inspector rail draws no {label}"));
        self.click(at);
    }

    /// A kept filter and an edited editor buffer, both unsaved, with the editor's pane focused and
    /// its text left. Answers the editor's file.
    fn with_both_unsaved(name: &str) -> (Self, PathBuf) {
        let mut win = Self::opened(name);
        win.keep_filter();
        win.click_into_the_editor();
        win.type_text("# typed in the editor\n");
        win.leave_the_text();
        let spec = win.app.chart_doc().spec_path.clone().expect("a file");
        assert!(win.app.chart_doc().editor_buffer().is_some());
        (win, spec)
    }

    /// Assert the editor's text reached its file and the kept filter is still a draft.
    fn assert_only_the_file_saved(&self, spec: &Path, from: &str) {
        let text = std::fs::read_to_string(spec).expect("the spec reads");
        assert!(text.contains("# typed in the editor"), "{from}: {text}");
        assert!(self.app.chart_doc().editor_buffer().is_none(), "{from}");
        assert!(
            !self.manifest().contains(&self.filter_step()),
            "{from} saved the Protocol as well"
        );
        assert!(self.app.title().contains(UNSAVED_MARK), "{from}");
    }
}

#[test]
fn the_inspectors_save_file_writes_the_editors_file_and_not_the_protocol() {
    let (mut win, spec) = Window::with_both_unsaved("rail_save_file");
    win.click_in_the_inspector(SAVE_FILE);
    win.assert_only_the_file_saved(&spec, "Save file");
}

#[test]
fn the_inspectors_save_protocol_writes_both() {
    let (mut win, spec) = Window::with_both_unsaved("rail_save_protocol");
    win.click_in_the_inspector(SAVE_PROTOCOL);
    let text = std::fs::read_to_string(&spec).expect("the spec reads");
    assert!(text.contains("# typed in the editor"), "{text}");
    win.assert_saved("by the inspector's button");
}

#[test]
fn save_spec_from_the_palette_writes_the_editors_file_and_not_the_protocol() {
    let (mut win, spec) = Window::with_both_unsaved("palette_save_spec");
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    win.type_text("save-spec");
    win.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    win.assert_only_the_file_saved(&spec, "save-spec");
}

/// Typed text and nothing else unsaved, in a Protocol whose chart was never saved: the editor's file
/// is then the generated temporary one, and no file of the Protocol's holds the text.
impl Window {
    fn with_only_the_editor_unsaved(name: &str) -> Self {
        let mut win = Self::opened(name);
        win.type_over_the_generated_chart();
        win
    }

    fn type_over_the_generated_chart(&mut self) {
        assert_eq!(self.dashboard(), None, "no chart is saved");
        self.click_into_the_editor();
        self.type_text("# typed in the editor\n");
        assert!(self.app.chart_doc().editor_buffer().is_some());
    }

    /// The text of the dashboard the Protocol keeps, if it keeps one.
    fn dashboard(&self) -> Option<String> {
        std::fs::read_to_string(
            self.dir()
                .join("dashboards")
                .join(format!("{}.yaml", self.name)),
        )
        .ok()
    }

    /// Assert the typed text is in the Protocol's dashboard and nothing is left to save.
    fn assert_the_dashboard_holds_the_text(&self, from: &str) {
        let text = self
            .dashboard()
            .unwrap_or_else(|| panic!("{from} wrote no dashboard: {}", self.said()));
        assert!(text.contains("# typed in the editor"), "{from}: {text}");
        assert!(!self.app.title().contains(UNSAVED_MARK), "{from}");
    }
}

#[test]
fn text_saved_only_to_the_generated_file_stays_unsaved_until_the_protocol_is_saved() {
    use brightfield_keys::Availability;

    // Reopened from its folder: a file just dropped in closes without asking.
    let mut win = Window::opened("generated_save_file");
    let ctx = win.ctx.clone();
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::Home);
    win.settle();
    let dir = win.dir();
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    win.type_over_the_generated_chart();
    win.leave_the_text();
    win.click_in_the_inspector(SAVE_FILE);
    assert!(win.app.chart_doc().editor_buffer().is_none(), "file saved");
    assert_eq!(win.dashboard(), None, "Save file wrote the Protocol");
    assert!(win.app.title().contains(UNSAVED_MARK), "the mark stays");
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(Availability::Available)
    );

    win.close_request();
    let question = win.app.close_question().expect("closing asks");
    assert_eq!(
        question.edits,
        vec!["YAML editor \u{b7} generated_save_file.yaml edited".to_owned()]
    );
    win.run(vec![press(egui::Key::Escape, egui::Modifiers::NONE)]);
    win.settle();

    win.click_in_the_inspector(SAVE_PROTOCOL);
    win.assert_the_dashboard_holds_the_text("Save Protocol after Save file");
}

/// A file just dropped in closes without asking and keeps its edits as a version, text the editor
/// saved only to the generated file with them.
#[test]
fn closing_a_dropped_file_keeps_text_saved_only_to_the_generated_file_as_a_version() {
    let store = brightfield_protocol::HistoryStore::At(scratch().join("versions"));
    let mut win = Window::with_only_the_editor_unsaved("generated_closed");
    win.app.set_history(Some(store.clone()));
    win.leave_the_text();
    win.click_in_the_inspector(SAVE_FILE);
    assert!(win.app.chart_doc().editor_buffer().is_none(), "file saved");

    win.close_request();
    assert_eq!(win.app.open_overlay(), None, "the close asked");
    assert!(win.app.front_door_is_live(), "{}", win.said());
    assert_eq!(win.dashboard(), None, "the close wrote the Protocol");
    let file = win.dir().join("dashboards").join("generated_closed.yaml");
    let kept = store.versions(&file).expect("the versions list");
    let newest = kept.versions.first().expect("a version was kept");
    let text = store.read_version(&file, &newest.id).expect("it reads");
    assert!(text.contains("# typed in the editor"), "{text}");
}

#[test]
fn save_protocol_writes_text_typed_over_a_generated_chart_into_the_dashboard() {
    let mut win = Window::with_only_the_editor_unsaved("generated_save_protocol");
    win.leave_the_text();
    win.click_in_the_inspector(SAVE_PROTOCOL);
    win.assert_the_dashboard_holds_the_text("Save Protocol");
}

#[test]
fn cmd_s_in_the_editor_writes_text_typed_over_a_generated_chart_into_the_dashboard() {
    let mut win = Window::with_only_the_editor_unsaved("generated_cmd_s");
    win.cmd_s();
    win.assert_the_dashboard_holds_the_text("Cmd+S in the editor");
}

impl Window {
    /// A never-saved chart reopened from its folder, with one version kept by an earlier close.
    fn reopened_with_a_kept_version(name: &str) -> Self {
        let store = brightfield_protocol::HistoryStore::At(scratch().join(name));
        let mut win = Self::opened(name);
        win.app.set_history(Some(store));
        win.click_into_the_editor();
        win.type_text("# typed earlier\n");
        win.leave_the_text();
        win.click_in_the_inspector(SAVE_FILE);
        win.close_request();
        assert!(win.app.front_door_is_live(), "{}", win.said());
        let dir = win.dir();
        win.app.open_queue().push(OpenRequest::Path(dir));
        win.settle();
        win
    }

    /// Step back to the version the close kept, from the Versions panel.
    fn step_back_to_the_kept_version(&mut self) {
        crate::support::harness::open_console(self, |w| &w.app, |w, e| w.run(e));
        let tab = self
            .app
            .rail_name_rect(LEDGER_RAIL, 2)
            .expect("the ledger rail drew its Versions tab")
            .center();
        self.click(tab);
        self.settle();
        let listing = self.app.chart_doc().versions().listing().clone();
        let cursor = self.app.chart_doc().versions().cursor().map(str::to_owned);
        assert!(
            self.app.chart_doc_mut().move_version_cursor(true),
            "the panel lists the version the close kept, with its cursor on {cursor:?}: \
             {listing:?}; the chart says {:?}; the window says {}",
            self.app.chart_doc().chart_fault(),
            self.said()
        );
        assert!(
            self.app.chart_doc_mut().step_back_to_cursor(),
            "stepped back to it: {}",
            self.said()
        );
        self.settle();
        assert!(self.app.chart_doc().stepped_back_to().is_some());
    }
}

/// Text typed after a step back to a kept version is what the save writes, not the version.
#[test]
fn text_typed_after_a_step_back_over_a_generated_chart_is_what_cmd_s_writes() {
    let mut win = Window::reopened_with_a_kept_version("generated_stepped");
    win.step_back_to_the_kept_version();
    win.type_over_the_generated_chart();
    win.cmd_s();
    win.assert_the_dashboard_holds_the_text("Cmd+S after a step back");
}

/// A step back made after the editor's save replaces that text, so the close question does not
/// list the text.
#[test]
fn the_close_question_leaves_out_editor_text_a_step_back_replaced() {
    let mut win = Window::reopened_with_a_kept_version("generated_replaced");
    win.type_over_the_generated_chart();
    win.leave_the_text();
    win.click_in_the_inspector(SAVE_FILE);
    win.step_back_to_the_kept_version();

    win.close_request();
    let edits = &win.app.close_question().expect("closing asks").edits;
    assert!(
        !edits.iter().any(|edit| edit.starts_with("YAML editor")),
        "text no Save writes is listed: {edits:?}"
    );
}

/// A dashboard written while the window shows a chart that was never saved is one the window never
/// read: the save leaves it as it is, says so, and keeps the typed text unsaved.
#[test]
fn text_typed_over_a_generated_chart_never_replaces_a_dashboard_the_window_did_not_read() {
    let store = brightfield_protocol::HistoryStore::At(scratch().join("not_read"));
    let mut win = Window::with_only_the_editor_unsaved("generated_not_read");
    win.app.set_history(Some(store.clone()));
    let file = win.dir().join("dashboards").join("generated_not_read.yaml");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("dashboards/");
    let authored = "# written by someone else\n";
    std::fs::write(&file, authored).expect("the dashboard writes");

    win.cmd_s();
    assert_eq!(win.dashboard().as_deref(), Some(authored), "{}", win.said());
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the text is unsaved"
    );
    assert!(
        win.said().contains("was not opened in this window"),
        "the window says why: {}",
        win.said()
    );

    win.close_request();
    if win.app.close_question().is_some() {
        win.run(vec![press(egui::Key::D, egui::Modifiers::NONE)]);
        win.settle();
    }
    assert_eq!(win.dashboard().as_deref(), Some(authored));
    let kept = store.versions(&file).expect("the versions list");
    let newest = kept.versions.first().expect("a version was kept");
    let text = store.read_version(&file, &newest.id).expect("it reads");
    assert!(text.contains("# typed in the editor"), "{text}");
}

/// Text typed into the generated chart's file while a new chart that was never saved is open over it.
/// The generated chart is set aside then, and its text is still work no file of the Protocol's
/// holds.
impl Window {
    /// The YAML editor on the generated chart's file, then a new chart opened over that chart.
    fn with_a_new_chart_over_the_editor(name: &str) -> Self {
        let mut win = Self::opened(name);
        win.open_a_new_chart_over_the_editor();
        win
    }

    fn open_a_new_chart_over_the_editor(&mut self) {
        assert_eq!(self.dashboard(), None, "no chart is saved");
        self.click_into_the_editor();
        let table = self
            .app
            .protocol_model()
            .table()
            .cloned()
            .expect("the window holds a table");
        let ctx = self.ctx.clone();
        assert!(self.app.open_draft(&ctx, &table), "{}", self.said());
        self.settle();
        assert_eq!(self.app.chart_doc().spec_path, None, "the draft is in view");
        assert!(
            !self.app.title().contains(UNSAVED_MARK),
            "nothing typed yet"
        );
    }

    /// Type into the editor and write only its file.
    fn save_only_the_file(&mut self) {
        self.click_into_the_editor();
        self.type_text("# typed in the editor\n");
        assert!(self.app.chart_doc().editor_buffer().is_some());
        self.leave_the_text();
        self.click_in_the_inspector(SAVE_FILE);
        assert!(self.app.chart_doc().editor_buffer().is_none(), "file saved");
        assert_eq!(self.dashboard(), None, "Save file wrote the Protocol");
    }

    /// A window that left by `to` and answered Save, over a picked new chart and text its Save
    /// cannot write because the dashboard on disk is one it never read. Asserts that the new chart
    /// was saved and that the window says the text was not.
    fn saved_on_the_way_out_with_text_it_cannot_write(
        name: &str,
        to: brightfield_shell::window::Leaving,
    ) -> Self {
        let mut win = Self::with_a_new_chart_over_the_editor(name);
        let store = brightfield_protocol::HistoryStore::At(scratch().join(name));
        win.app.set_history(Some(store));
        win.save_only_the_file();
        win.pick_the_first_chart();
        let file = win.dir().join("dashboards").join(format!("{name}.yaml"));
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("dashboards/");
        std::fs::write(&file, "# written by someone else\n").expect("the dashboard writes");

        let ctx = win.ctx.clone();
        win.app.leave(&ctx, to);
        win.settle();
        assert!(!win.closed, "the way out asks first");
        win.app
            .answer_close_question(&ctx, brightfield_shell::overlays::CloseAnswer::SaveAndClose);
        win.settle();
        assert_eq!(win.charts().len(), 1, "the new chart was saved");
        assert!(
            win.said()
                .contains("Your YAML edits were not saved to the dashboard"),
            "{}",
            win.said()
        );
        win
    }

    /// Put the four-square's first chart on the draft.
    fn pick_the_first_chart(&mut self) {
        let ctx = self.ctx.clone();
        assert!(self.app.pick_suggestion(&ctx, 0), "{}", self.said());
        self.settle();
    }

    /// The text of each chart file under `charts/`.
    fn charts(&self) -> Vec<String> {
        std::fs::read_dir(self.dir().join("charts"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).expect("the chart reads"))
            .collect()
    }
}

#[test]
fn cmd_s_in_the_editor_under_a_new_chart_writes_the_text_into_the_dashboard() {
    let mut win = Window::with_a_new_chart_over_the_editor("behind_cmd_s");
    win.click_into_the_editor();
    win.type_text("# typed in the editor\n");
    win.cmd_s();
    win.assert_the_dashboard_holds_the_text("Cmd+S under a new chart");
    assert_eq!(win.app.chart_doc().spec_path, None, "the draft stays open");

    // The editor is on the dashboard's own file now, so the next text goes straight into it.
    win.click_into_the_editor();
    win.type_text("# typed again\n");
    win.cmd_s();
    let text = win.dashboard().expect("the dashboard");
    assert!(text.contains("# typed again"), "{text}");
    assert!(!win.app.title().contains(UNSAVED_MARK));
}

#[test]
fn closing_under_a_new_chart_keeps_text_saved_only_to_the_generated_file_as_a_version() {
    let store = brightfield_protocol::HistoryStore::At(scratch().join("behind_versions"));
    let mut win = Window::with_a_new_chart_over_the_editor("behind_closed");
    win.app.set_history(Some(store.clone()));
    win.save_only_the_file();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the text is unsaved"
    );

    win.close_request();
    assert!(win.app.front_door_is_live(), "{}", win.said());
    let file = win.dir().join("dashboards").join("behind_closed.yaml");
    let kept = store.versions(&file).expect("the versions list");
    let newest = kept.versions.first().expect("a version was kept");
    let text = store.read_version(&file, &newest.id).expect("it reads");
    assert!(text.contains("# typed in the editor"), "{text}");
}

#[test]
fn the_close_question_under_a_new_chart_lists_text_saved_only_to_the_generated_file() {
    // Reopened from its folder: a file just dropped in closes without asking.
    let mut win = Window::opened("behind_asks");
    let ctx = win.ctx.clone();
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::Home);
    win.settle();
    let dir = win.dir();
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    win.open_a_new_chart_over_the_editor();
    win.save_only_the_file();

    win.close_request();
    let question = win.app.close_question().expect("closing asks");
    assert_eq!(
        question.edits,
        vec!["YAML editor \u{b7} behind_asks.yaml edited".to_owned()]
    );
}

#[test]
fn saving_a_picked_new_chart_saves_the_text_behind_it_too() {
    let mut win = Window::with_a_new_chart_over_the_editor("behind_picked");
    win.save_only_the_file();
    win.pick_the_first_chart();
    assert!(win.app.title().contains(UNSAVED_MARK));

    win.click_in_the_inspector(SAVE_PROTOCOL);
    win.assert_the_dashboard_holds_the_text("Save under a picked chart");
    assert!(!win.said().contains("YAML edits"), "{}", win.said());
    let charts = win.charts();
    assert_eq!(charts.len(), 1, "the new chart has its own file");
    assert!(!charts[0].contains("# typed in the editor"), "{charts:?}");
}

/// The dashboard on disk is one the window never read, so the text behind the new chart cannot be
/// written into it. Saving the new chart drops the chart behind it, so the text goes to Versions.
#[test]
fn saving_a_picked_new_chart_keeps_text_it_cannot_write_as_a_version() {
    let store = brightfield_protocol::HistoryStore::At(scratch().join("behind_not_read"));
    let mut win = Window::with_a_new_chart_over_the_editor("behind_unwritten");
    win.app.set_history(Some(store.clone()));
    win.save_only_the_file();
    win.pick_the_first_chart();
    let file = win.dir().join("dashboards").join("behind_unwritten.yaml");
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("dashboards/");
    let authored = "# written by someone else\n";
    std::fs::write(&file, authored).expect("the dashboard writes");

    win.click_in_the_inspector(SAVE_PROTOCOL);
    assert_eq!(win.dashboard().as_deref(), Some(authored), "{}", win.said());
    assert_eq!(win.charts().len(), 1, "the new chart was saved");
    assert!(
        win.said()
            .contains("Your YAML edits were not saved to the dashboard"),
        "the window says the text is only in Versions: {}",
        win.said()
    );
    let kept = store.versions(&file).expect("the versions list");
    let newest = kept.versions.first().expect("a version was kept");
    let text = store.read_version(&file, &newest.id).expect("it reads");
    assert!(text.contains("# typed in the editor"), "{text}");
}

/// Save on the way out writes the picked chart but can only keep the text in Versions. The window
/// stays to say so, and the next quit goes through.
#[test]
fn quitting_with_a_save_that_only_kept_the_text_stays_to_say_so() {
    use brightfield_shell::window::Leaving;
    let mut win =
        Window::saved_on_the_way_out_with_text_it_cannot_write("behind_quit", Leaving::Quit);
    assert!(!win.closed, "the window closed over the banner");

    let ctx = win.ctx.clone();
    win.app.leave(&ctx, Leaving::Quit);
    win.settle();
    assert!(win.closed, "nothing is unsaved now: {}", win.said());
}

/// Any other way out of the same Save goes ahead, since the window is still there to show the
/// banner.
#[test]
fn going_home_with_a_save_that_only_kept_the_text_goes_and_says_so() {
    let win = Window::saved_on_the_way_out_with_text_it_cannot_write(
        "behind_home",
        brightfield_shell::window::Leaving::Home,
    );
    assert!(win.app.front_door_is_live(), "{}", win.said());
    assert!(!win.said().contains("could not be saved"), "{}", win.said());
}

#[test]
fn closing_the_new_chart_puts_back_a_chart_whose_text_is_still_unsaved() {
    let mut win = Window::with_a_new_chart_over_the_editor("behind_put_back");
    let store = brightfield_protocol::HistoryStore::At(scratch().join("behind_put_back"));
    win.app.set_history(Some(store));
    win.save_only_the_file();
    let ctx = win.ctx.clone();
    win.app
        .leave(&ctx, brightfield_shell::window::Leaving::CloseDraft);
    win.settle();
    assert!(win.app.chart_doc().spec_path.is_some(), "the chart is back");
    assert!(win.app.title().contains(UNSAVED_MARK), "still unsaved");

    win.click_in_the_inspector(SAVE_PROTOCOL);
    win.assert_the_dashboard_holds_the_text("Save after closing the new chart");
}

/// The modification time of `arcform.yaml` and of each file under `panels/` and `models/`.
fn modification_times(dir: &Path) -> Vec<(PathBuf, SystemTime)> {
    let mut files = vec![dir.join("arcform.yaml")];
    for sub in ["dashboards", "panels", "models"] {
        if let Ok(entries) = std::fs::read_dir(dir.join(sub)) {
            files.extend(entries.flatten().map(|e| e.path()));
        }
    }
    files.sort();
    files
        .into_iter()
        .map(|f| {
            let modified = std::fs::metadata(&f)
                .and_then(|m| m.modified())
                .expect("a modification time");
            (f, modified)
        })
        .collect()
}

#[test]
fn cmd_s_on_the_dashboard_records_a_kept_filter() {
    let mut win = Window::opened("cmd_s_dashboard");
    win.keep_filter();
    assert!(
        win.ctx.memory(|m| m.focused()).is_none(),
        "no text field holds the keyboard"
    );

    win.cmd_s();

    win.assert_saved("on the dashboard");
}

#[test]
fn nothing_is_written_under_panels_by_any_save() {
    let mut win = Window::opened("cmd_s_no_panels");
    win.keep_filter();

    win.cmd_s();

    win.assert_nothing_under_panels("on the dashboard");
    assert!(
        brightfield_model::panel_capture::dashboard_file(&win.dir(), "cmd_s_no_panels").is_file(),
        "the dashboard is under dashboards/: {}",
        win.said()
    );
}

#[test]
fn cmd_s_saves_from_the_grid_the_navigator_and_the_inspector() {
    for (name, pane) in [
        (
            "cmd_s_grid",
            PaneKey::new(brightfield_shell::data_grid::DATA),
        ),
        (
            "cmd_s_navigator",
            PaneKey::new(brightfield_shell::protocol::OUTLINE),
        ),
        (
            "cmd_s_inspector",
            PaneKey::new(brightfield_shell::protocol::INSPECTOR),
        ),
    ] {
        let mut win = Window::opened(name);
        win.keep_filter();
        assert!(win.app.focus_pane(pane), "{pane:?} is in the window");
        win.settle();
        assert_eq!(win.app.focused_pane(), Some(pane));

        win.cmd_s();

        win.assert_saved(&format!("with {pane:?} focused"));
    }
}

#[test]
fn cmd_s_while_typing_sql_saves_the_protocol_and_types_nothing() {
    let mut win = Window::opened("cmd_s_typing");
    win.keep_filter();
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    let statement = "SELECT * FROM cmd_s_typing";
    win.type_text(statement);
    assert_eq!(
        win.app.typed_statement(),
        Some(statement),
        "the statement form holds what was typed"
    );

    win.cmd_s();

    win.assert_saved("while typing SQL");
    assert_eq!(
        win.app.typed_statement(),
        Some(statement),
        "Cmd+S typed nothing into the statement"
    );
}

#[test]
fn cmd_s_in_the_editor_saves_the_buffer_then_the_protocol() {
    let mut win = Window::opened("cmd_s_editor");
    win.keep_filter();
    win.click_into_the_editor();
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the editor's buffer has a file");
    let before = std::fs::read_to_string(&spec).expect("the spec reads");
    win.type_text("# typed in the editor\n");

    win.cmd_s();

    let after = std::fs::read_to_string(&spec).expect("the spec reads");
    assert_ne!(after, before, "Cmd+S in the editor saved its buffer");
    assert!(
        after.contains("# typed in the editor"),
        "the buffer's text is in the file: {after}"
    );
    let manifest = win.manifest();
    assert!(
        manifest.contains(&win.filter_step()),
        "…and then the Protocol: {manifest}; {}",
        win.said()
    );
}

#[test]
fn cmd_option_s_in_the_editor_saves_nothing() {
    // Cmd+Option+S is Share's chord: with the editor holding the keyboard it
    // writes neither the buffer nor the Protocol, and Share, like Run, leaves
    // its key alone while a text field has the keyboard.
    let mut win = Window::opened("cmd_alt_s_editor");
    win.keep_filter();
    win.click_into_the_editor();
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the editor's buffer has a file");
    let before = std::fs::read_to_string(&spec).expect("the spec reads");
    win.type_text("# typed in the editor\n");

    win.run(vec![press(egui::Key::S, command() | egui::Modifiers::ALT)]);
    win.settle();

    let after = std::fs::read_to_string(&spec).expect("the spec reads");
    assert_eq!(after, before, "Cmd+Option+S in the editor saved its buffer");
    assert!(
        !win.manifest().contains(&win.filter_step()),
        "Cmd+Option+S in the editor saved the Protocol"
    );
    assert_eq!(
        win.app.open_overlay(),
        None,
        "Cmd+Option+S opened a menu over the focused editor"
    );
}

#[test]
fn cmd_s_with_nothing_pending_writes_nothing() {
    let mut win = Window::opened("cmd_s_nothing");
    assert!(!win.app.title().contains(UNSAVED_MARK));
    let before = modification_times(&win.dir());
    // A file written now would carry a later time than any written before this, on a filesystem
    // whose clock is coarser than the test.
    std::thread::sleep(Duration::from_millis(1100));

    win.cmd_s();

    assert_eq!(modification_times(&win.dir()), before);
}

/// **Cmd+S with nothing to save says so in plain words**, and with a field of the grid's foot row
/// being edited it says the rows are a preview and how the preview is kept.
#[test]
fn cmd_s_with_nothing_to_save_says_what_stands() {
    use brightfield_keys::Availability;
    use brightfield_shell::grid_foot::FootField;

    let mut win = Window::opened("cmd_s_says");
    let nothing = "Nothing to save: every change is saved.";
    assert_eq!(
        win.app.availability_of("save-protocol"),
        Some(Availability::Missing(nothing.to_owned()))
    );
    win.cmd_s();
    assert_eq!(win.app.menu_said(), Some(nothing));

    win.app
        .chart_doc_mut()
        .foot_offer(FootField::Where, CONDITION.to_owned());
    win.settle();
    let Some(Availability::Missing(preview)) = win.app.availability_of("save-protocol") else {
        panic!("a previewed condition is not a change to save");
    };
    assert_eq!(
        preview,
        "Nothing to save: the filter under the grid is a preview. Press Enter to keep it, then \
         Save to record it as a step."
    );
}

#[test]
fn cmd_s_on_a_one_source_protocol_shows_the_step_on_the_spine() {
    let mut win = Window::opened("cmd_s_spine");
    win.keep_filter();

    win.cmd_s();

    win.assert_saved("on a one-source Protocol");
    if win.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
        win.app.open_queue().ask_verb("cycle-spine-width");
        win.settle();
    }
    let step = win.filter_step();
    let drawn: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .map(|r| r.label.clone())
        .collect();
    assert!(
        drawn.contains(&step),
        "the spine shows the recorded step {step}: {drawn:?}"
    );

    // Run it: the record of a run of the Protocol's steps is taken onto the strip.
    win.run(vec![press(egui::Key::Enter, command())]);
    assert!(
        win.app.run_in_progress(),
        "cmd-enter started a run: {}",
        win.said()
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    assert!(
        win.app.protocol_model().run().is_some(),
        "the strip took on the run's record: {}",
        win.said()
    );
    assert!(
        win.app.protocol_model().step_ran(&step),
        "the record says the recorded step ran: {}",
        win.said()
    );
}

#[test]
fn cmd_s_saves_an_edited_buffer_when_the_editor_does_not_have_the_keyboard() {
    let mut win = Window::opened("cmd_s_buffer_unfocused");
    win.keep_filter();
    win.click_into_the_editor();
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the editor's buffer has a file");
    win.type_text("# typed, then left\n");
    // The keyboard and the focus go elsewhere: the grid holds the focus, and no text field the
    // keys.
    win.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.settle();
    assert!(win.ctx.memory(|m| m.focused()).is_none());

    win.cmd_s();

    let after = std::fs::read_to_string(&spec).expect("the spec reads");
    assert!(
        after.contains("# typed, then left"),
        "Cmd+S away from the editor saved its buffer: {after}"
    );
    win.assert_saved("away from an edited editor");
}

#[test]
fn a_second_cmd_s_keeps_the_made_with_and_the_recorded_steps() {
    let mut win = Window::opened("cmd_s_twice");
    win.keep_filter();
    win.cmd_s();
    win.assert_saved("the first time");
    let first = win.manifest();

    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some(CONDITION.to_owned()),
            order: Some("median_income".to_owned()),
        });
    win.settle();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the order is a draft"
    );

    win.cmd_s();

    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "the second Cmd+S took the mark off: {}",
        win.said()
    );
    let manifest = win.manifest();
    let steps: Vec<String> = brightfield_protocol::parse_manifest_str(&manifest)
        .expect("the manifest parses")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    let first_steps: Vec<String> = brightfield_protocol::parse_manifest_str(&first)
        .expect("the first manifest parses")
        .top_level_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert!(
        first_steps.iter().all(|s| steps.contains(s)),
        "every step the first save left is still there: {first_steps:?} in {steps:?}"
    );
    assert!(
        steps.contains(&win.filter_step()),
        "the recorded filter: {steps:?}"
    );
    assert!(
        steps.iter().any(|s| s.contains("median_income")),
        "and the recorded order: {steps:?}"
    );
    assert!(
        steps.len() > first_steps.len(),
        "the second save added a step: {steps:?}"
    );
    assert!(
        first_steps.iter().any(|s| s != &win.filter_step()),
        "the steps the Protocol was made with are among them: {first_steps:?}"
    );
}

#[test]
fn cmd_s_on_a_protocol_opened_as_a_folder_of_two_tables() {
    scratch();
    let dir = scratch().join("input").join("cmd_s_folder");
    std::fs::create_dir_all(&dir).expect("an input folder");
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/california_housing_sample.csv"),
        dir.join("cmd_s_houses.csv"),
    )
    .expect("the housing sample copies");
    std::fs::write(
        dir.join("regions.csv"),
        "region,manager\nnorth,Ann\nsouth,Bo\n",
    )
    .expect("the second table writes");
    let mut win = Window {
        app: MeridianApp::headless(Boot::empty(), Mode::Light)
            .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
        ctx: egui::Context::default(),
        name: "cmd_s_folder".to_owned(),
        time: 0.0,
        closed: false,
    };
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    if win.app.sources_browser().is_some() {
        win.run(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        win.settle();
    }
    assert!(
        win.app.model_pane().is_some(),
        "two tables open the model: {}",
        win.said()
    );
    assert!(!win.app.title().contains(UNSAVED_MARK));
    // Discovery's full pass rewrites the folder's steps when it lands; it is let land first, so
    // what is measured is Cmd+S alone.
    discovery_landed(&mut win);

    // On the model, nothing is a draft: making the Protocol and its joins are kept at once.
    let before = modification_times(&win.dir());
    std::thread::sleep(Duration::from_millis(1100));
    win.cmd_s();
    assert_eq!(
        modification_times(&win.dir()),
        before,
        "Cmd+S on the model writes nothing"
    );
    assert!(win.said().is_empty(), "and says nothing: {}", win.said());

    // From a table's grid, a kept filter is a draft that Cmd+S saves.
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_model_in_grid(
            &ctx,
            &brightfield_render::model_scene::Selection::Dataset("cmd_s_houses".into())
        ),
        "the table opens in the grid: {}",
        win.said()
    );
    win.settle();
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some(CONDITION.to_owned()),
            order: None,
        });
    win.settle();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the filter is a draft"
    );

    win.cmd_s();

    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "Cmd+S from the folder Protocol's grid saved the filter: {}",
        win.said()
    );
    assert!(win.said().is_empty(), "with no refusal: {}", win.said());
    let manifest = win.manifest();
    assert!(
        manifest.contains("cmd_s_houses_filtered_by_house_age"),
        "the step is recorded into the Protocol's own manifest: {manifest}"
    );
    assert!(
        !win.dir().join(".grid").join("arcform.yaml").exists(),
        "and nothing manifest-like is left beside the grid's rows"
    );
    let step = "cmd_s_houses_filtered_by_house_age";
    let drawn: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .map(|r| r.label.clone())
        .collect();
    assert!(
        drawn.iter().any(|l| l == step),
        "the spine shows the recorded step after the Save: {drawn:?}"
    );

    // Run it: the record of the run of the Protocol's steps is taken onto the strip.
    win.run(vec![press(egui::Key::Enter, command())]);
    assert!(
        win.app.run_in_progress(),
        "cmd-enter started a run: {}",
        win.said()
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();
    assert!(
        win.app.protocol_model().run().is_some(),
        "the strip took on the run's record: {}",
        win.said()
    );
    assert!(
        win.app.protocol_model().step_ran(step),
        "the record says the recorded step ran: {}",
        win.said()
    );
    assert_eq!(
        grid_files(&win.dir()),
        ["cmd_s_houses.parquet"],
        "the grid's folder holds its rows alone"
    );
}

/// The files the grid's copies of a folder Protocol's rows are kept in, by name.
fn grid_files(dir: &Path) -> Vec<String> {
    fn walk(at: &Path, base: &Path, into: &mut Vec<String>) {
        if let Ok(entries) = std::fs::read_dir(at) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, base, into);
                } else {
                    into.push(
                        path.strip_prefix(base)
                            .expect("under the folder")
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
    }
    let base = dir.join(".grid");
    let mut found = Vec::new();
    walk(&base, &base, &mut found);
    found.sort();
    found
}

/// Wait for the model pane's discovery pass to land.
fn discovery_landed(win: &mut Window) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.model_pane().is_some_and(|pane| pane.discovering()) {
        assert!(Instant::now() < deadline, "discovery's pass did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(20));
    }
    win.settle();
}

/// A window over a folder Protocol named `name`, of orders, in a table named `orders`, and the
/// stores they were taken in, with the model on it and discovery landed.
fn orders_and_stores(name: &str, orders: &str) -> Window {
    scratch();
    let dir = scratch().join("input").join(name);
    std::fs::create_dir_all(&dir).expect("an input folder");
    let mut rows = String::from("order_id,store_id,amount\n");
    for i in 1..=60 {
        rows.push_str(&format!("{i},{},{}\n", i % 5 + 1, i * 3));
    }
    std::fs::write(dir.join(format!("{orders}.csv")), rows).expect("the orders write");
    std::fs::write(
        dir.join("stores.csv"),
        "store_id,city\n1,Perth\n2,Darwin\n3,Hobart\n4,Cairns\n5,Broome\n",
    )
    .expect("the stores write");
    let mut win = Window {
        app: MeridianApp::headless(Boot::empty(), Mode::Light)
            .running_with(Some(Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")))),
        ctx: egui::Context::default(),
        name: name.to_owned(),
        time: 0.0,
        closed: false,
    };
    win.app.open_queue().push(OpenRequest::Path(dir));
    win.settle();
    if win.app.sources_browser().is_some() {
        win.run(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        win.settle();
    }
    discovery_landed(&mut win);
    win
}

/// The name of the model's join between orders and stores.
fn the_join(win: &Window) -> String {
    let pane = win
        .app
        .model_pane()
        .unwrap_or_else(|| panic!("two tables open the model: {}", win.said()));
    pane.model
        .relationships
        .first()
        .unwrap_or_else(|| panic!("the model joins orders to stores: {:?}", pane.model))
        .name
        .clone()
}

/// Open the model's `target` in the grid, asserting it opened.
fn open_in_grid(win: &mut Window, target: brightfield_render::model_scene::Selection) {
    let ctx = win.ctx.clone();
    assert!(
        win.app.open_model_in_grid(&ctx, &target),
        "{target:?} opens in the grid: {}",
        win.said()
    );
    win.settle();
}

/// A window over a folder Protocol of orders and the stores they were taken in, named `name`,
/// with the grid of the model's join between them open, and the join's name.
fn joined_grid(name: &str) -> (Window, String) {
    let mut win = orders_and_stores(name, "orders");
    let join = the_join(&win);
    open_in_grid(
        &mut win,
        brightfield_render::model_scene::Selection::Relationship(join.clone()),
    );
    (win, join)
}

/// Throw a log scale on a tile of the grid's dashboard, as an unsaved chart edit.
fn throw_a_log_scale(win: &mut Window) {
    let thrown = (0..8).any(|plot| {
        win.app.chart_doc_mut().set_plot_scale(
            plot,
            brightfield_spec::layout::PlotAxis::Y,
            brightfield_spec::layout::ScaleType::Log,
        )
    });
    assert!(thrown, "a tile took the log scale: {}", win.said());
    win.settle();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the chart edit is a draft"
    );
}

/// The grid's chart file, absolute, as the chart document names it.
fn grid_chart(win: &Window) -> Option<PathBuf> {
    win.app
        .chart_doc()
        .spec_path
        .as_deref()
        .map(|p| std::path::absolute(p).expect("an absolute path"))
}

#[test]
fn a_joins_grid_materialises_a_step_and_records_its_view() {
    let (mut win, join) = joined_grid("cmd_s_joined");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("opening a model join materialises a step in model.ossie.yaml");
    assert!(
        win.manifest().contains(&step_name),
        "materialised join step {step_name} is in arcform.yaml"
    );

    let before = modification_times(&win.dir());
    std::thread::sleep(Duration::from_millis(1100));

    win.cmd_s();

    assert_eq!(
        modification_times(&win.dir()),
        before,
        "an idle Cmd+S on a materialised join's grid writes nothing"
    );
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("amount > 30".to_owned()),
            order: None,
        });
    win.settle();
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "a view on a materialised join step is a draft: {}",
        win.app.title()
    );
    win.cmd_s();
    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "Cmd+S recorded the view on the materialised join step: {}",
        win.said()
    );
    assert!(
        win.manifest()
            .contains(&format!("{step_name}_filtered_by_amount")),
        "the filter step is recorded into arcform.yaml: {}",
        win.manifest()
    );
    assert!(
        !win.dir().join(".grid").join("arcform.yaml").exists(),
        "nothing manifest-like is written beside the grid's rows"
    );
    let files = grid_files(&win.dir());
    assert!(
        files.iter().all(|f| f.ends_with(".parquet"))
            && files.iter().any(|f| f == &format!("{step_name}.parquet")),
        "the grid's folder holds Parquet snapshots only, including {step_name}.parquet: {files:?}"
    );
    assert!(win.said().is_empty(), "nothing is refused: {}", win.said());
}

#[test]
fn run_on_a_just_opened_csv_shows_its_run_on_the_strip() {
    let mut win = Window::opened("run_fresh");
    // The open's own run is on the strip from the start.
    let opened_with = win
        .app
        .protocol_model()
        .run()
        .map(|r| r.run_id.clone())
        .unwrap_or_else(|| panic!("the open's run is on the strip: {}", win.said()));

    win.run(vec![press(egui::Key::Enter, command())]);
    assert!(
        win.app.run_in_progress(),
        "cmd-enter started a run: {}",
        win.said()
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();

    let ran = win.app.protocol_model().run().map(|r| r.run_id.clone());
    assert!(
        ran.is_some() && ran.as_deref() != Some(opened_with.as_str()),
        "the strip took on the new run of a Protocol with nothing recorded yet: {ran:?}; {}",
        win.said()
    );
}

#[test]
fn cmd_s_away_from_the_editor_never_writes_over_a_change_on_disk() {
    let mut win = Window::opened("cmd_s_buffer_conflict");
    win.click_into_the_editor();
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the editor's buffer has a file");
    win.type_text("# typed in the editor\n");
    win.ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    assert!(win
        .app
        .focus_pane(PaneKey::new(brightfield_shell::data_grid::DATA)));
    win.settle();
    // Someone else changes the file while the buffer is unsaved.
    let external = format!(
        "{}# changed outside\n",
        std::fs::read_to_string(&spec).expect("the spec reads")
    );
    std::fs::write(&spec, &external).expect("the outside change writes");

    win.cmd_s();
    win.cmd_s();

    assert_eq!(
        std::fs::read_to_string(&spec).expect("the spec reads"),
        external,
        "two presses away from the editor did not write over the change"
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == "Could not save editor changes"
                && n.body
                    .as_deref()
                    .is_some_and(|b| b.contains("changed on disk"))),
        "a banner says why: {}",
        win.said()
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "the buffer is still unsaved"
    );
}

#[test]
fn a_statement_typed_on_a_joins_grid_is_kept_and_recorded() {
    let (mut win, join) = joined_grid("cmd_s_join_typed");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("materialised join step");

    // When `views_are_steps` is disabled, a typed statement is refused with the banner.
    win.app.chart_doc_mut().set_views_are_steps(false);
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    win.type_text(&format!("select * from \"{step_name}\""));
    assert!(
        win.app.finish_typed_reads(Duration::from_secs(60)),
        "the read did not finish: {}",
        win.said()
    );
    win.run(vec![press(egui::Key::Enter, command())]);
    win.settle();
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "nothing is kept when views_are_steps is false"
    );
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.body.as_deref() == Some(brightfield_shell::window::NOT_KEPT_ON_A_JOIN_BODY)),
        "a banner says why: {}",
        win.said()
    );

    // Over the materialised join step (`views_are_steps == true`), a typed SQL aggregation is kept and recorded.
    win.app.chart_doc_mut().set_views_are_steps(true);
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    win.type_text(&format!(
        "select store_id, sum(amount) as total from \"{step_name}\" group by store_id"
    ));
    assert!(
        win.app.finish_typed_reads(Duration::from_secs(60)),
        "the read did not finish: {}",
        win.said()
    );
    win.run(vec![press(egui::Key::Enter, command())]);
    win.settle();
    assert_eq!(
        win.app.chart_doc().typed_steps().len(),
        1,
        "typed statement over materialised join is kept"
    );
    assert!(
        win.app.title().contains(UNSAVED_MARK),
        "kept statement marks the document unsaved"
    );
    let kept_name = win.app.chart_doc().typed_steps()[0].name.clone();
    win.cmd_s();
    assert!(
        win.manifest().contains(&kept_name),
        "Cmd+S records the typed step on the materialised join: {}",
        win.manifest()
    );
}

#[test]
fn run_on_a_joins_grid_runs_the_protocol_and_shows_its_run() {
    let (mut win, _) = joined_grid("cmd_s_join_run");
    let before = win.app.protocol_model().run().map(|r| r.run_id.clone());

    win.run(vec![press(egui::Key::Enter, command())]);
    assert!(
        win.app.run_in_progress(),
        "cmd-enter started a run: {}",
        win.said()
    );
    let deadline = Instant::now() + Duration::from_secs(120);
    while win.app.run_outstanding() {
        assert!(Instant::now() < deadline, "the run did not land");
        win.run(Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    win.settle();

    let ran = win.app.protocol_model().run().map(|r| r.run_id.clone());
    assert!(
        ran.is_some() && ran != before,
        "the strip shows the run of the Protocol: {ran:?}; {}",
        win.said()
    );
    assert_eq!(
        win.app.protocol_model().run().map(|r| r.protocol.clone()),
        Some("cmd_s_join_run".to_owned()),
        "the run is the Protocol's own"
    );
}

#[test]
fn a_joins_chart_is_saved_apart_from_the_tables_and_read_back() {
    let (mut win, join) = joined_grid("cmd_s_join_chart");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("materialised join step");
    // A table's panel for `orders`, which the materialised join's chart must not touch.
    let panels = win.dir().join("dashboards");
    std::fs::create_dir_all(&panels).expect("the dashboards folder");
    let table_panel = brightfield_model::panel_capture::dashboard_file(&win.dir(), "orders");
    std::fs::write(&table_panel, "# a table's panel\n").expect("the table's panel writes");
    let join_panel = brightfield_model::panel_capture::table_dashboard_file(&win.dir(), &step_name);

    throw_a_log_scale(&mut win);

    win.cmd_s();

    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "Cmd+S saved the join's chart: {}",
        win.said()
    );
    win.assert_nothing_under_panels("on a join's chart");
    let saved = std::fs::read_to_string(&join_panel).expect("the join's chart is written");
    assert!(saved.contains("log"), "{saved}");
    assert_eq!(
        std::fs::read_to_string(&table_panel).expect("the table's panel reads"),
        "# a table's panel\n",
        "the table's panel is untouched"
    );
    assert_eq!(
        grid_files(&win.dir()),
        [format!("{step_name}.parquet")],
        "nothing is written beside the join step's rows"
    );

    // Back to the model and into the join's grid again: the chart reads back from its file.
    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    let ctx = win.ctx.clone();
    assert!(win.app.open_model_in_grid(
        &ctx,
        &brightfield_render::model_scene::Selection::Relationship(join.clone())
    ));
    win.settle();
    assert_eq!(
        win.app
            .chart_doc()
            .spec_path
            .as_deref()
            .map(|p| std::path::absolute(p).unwrap()),
        Some(std::path::absolute(&join_panel).unwrap()),
        "the join's grid opens its saved chart"
    );
}

#[test]
fn a_join_named_as_a_table_takes_none_of_the_tables_steps() {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores("cmd_s_join_named_orders", "orders");
    let spine = |win: &Window| -> Vec<String> {
        win.app
            .spine_rows()
            .iter()
            .map(|r| r.label.clone())
            .collect()
    };

    // A step recorded on the orders table's grid.
    open_in_grid(&mut win, Selection::Dataset("orders".into()));
    let before = spine(&win);
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("amount > 30".to_owned()),
            order: None,
        });
    win.settle();
    win.cmd_s();
    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "the filter was saved: {}",
        win.said()
    );
    let step = "orders_filtered_by_amount";
    assert!(
        !before.iter().any(|l| l == step) && spine(&win).iter().any(|l| l == step),
        "the table's grid shows the step it recorded: {:?}",
        spine(&win)
    );

    // The join renamed to the table's name, which the model allows.
    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    let join = the_join(&win);
    let pane = win.app.model_pane_mut().expect("the model is open");
    let mut model = pane.model.clone();
    model
        .relationships
        .iter_mut()
        .find(|r| r.name == join)
        .expect("the join")
        .name = "orders".to_owned();
    pane.save_model(model).expect("the renamed join is written");
    win.settle();

    open_in_grid(&mut win, Selection::Relationship("orders".into()));
    let join_step = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == "orders"))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("renamed relationship materialises under a disambiguated step name");
    assert_ne!(
        join_step, "orders",
        "materialised join step never collides with the table named orders"
    );

    // The orders table's chain holds its filter and the materialised join step, while
    // ModelGrid::Join still takes no table steps.
    let rows = std::path::absolute(win.dir().join(".grid").join("orders.parquet"))
        .expect("an absolute path");
    let mut opened =
        brightfield_shell::data_file::open(&rows.to_string_lossy()).expect("the table's rows open");
    opened.protocol.dir = win.dir();
    let chain = |grid| {
        let mut protocol = opened.protocol.clone();
        protocol.model_grid = Some(grid);
        protocol
            .inputs_with_last_run()
            .expect("the grid's Protocol builds")
            .generated
            .map(|g| g.steps.into_iter().map(|s| s.name).collect::<Vec<_>>())
    };
    assert_eq!(
        chain(brightfield_shell::one_step::ModelGrid::Table),
        Some(vec![step.to_owned(), join_step]),
        "the orders table's chain holds its filter and the materialised join step"
    );
    assert_eq!(
        chain(brightfield_shell::one_step::ModelGrid::Join),
        Some(Vec::new()),
        "ModelGrid::Join takes none of the table's steps"
    );
}

/// A step saved from one table's grid that reads a second table, on a step saved from the
/// first: the second table's grid lists it, and a read of it there makes the step it stands on
/// too, so the read has rows rather than DuckDB's word that no such table exists. A statement
/// over it, kept and saved on that grid, previews the same.
#[test]
fn a_step_reading_a_step_of_another_table_reads_from_the_second_tables_grid() {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores("cmd_s_join_reads_a_filter", "orders");

    // A filter saved on the orders table's grid, and a join of it to the stores table.
    open_in_grid(&mut win, Selection::Dataset("orders".into()));
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("amount > 30".to_owned()),
            order: None,
        });
    win.settle();
    win.cmd_s();
    let filter = "orders_filtered_by_amount";
    assert!(
        win.manifest().contains(filter),
        "the filter was saved: {}",
        win.said()
    );
    let join = brightfield_shell::operation::StepRequest {
        long_name: "join-tables".to_owned(),
        on: Some(filter.to_owned()),
        reads: vec![("other".to_owned(), "stores".to_owned())],
        args: [("using".to_owned(), "store_id".to_owned())]
            .into_iter()
            .collect(),
    };
    brightfield_shell::operation::record_step(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        &win.dir(),
        "joined",
        &join,
    )
    .unwrap_or_else(|e| panic!("arc records the join: {e}"));

    // The stores table's grid, whose chain, read as the window reads it, holds the filter the
    // join stands on, though the filter is the orders table's.
    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    open_in_grid(&mut win, Selection::Dataset("stores".into()));
    let rows = std::path::absolute(win.dir().join(".grid").join("stores.parquet"))
        .expect("an absolute path");
    let mut opened =
        brightfield_shell::data_file::open(&rows.to_string_lossy()).expect("the stores rows open");
    opened.protocol.dir = win.dir();
    opened.protocol.model_grid = Some(brightfield_shell::one_step::ModelGrid::Table);
    let chain = opened
        .protocol
        .inputs_with_last_run()
        .expect("the grid's Protocol builds")
        .generated
        .map(|g| g.steps.into_iter().map(|s| s.name).collect::<Vec<_>>());
    assert_eq!(
        chain,
        Some(vec![filter.to_owned(), "joined".to_owned()]),
        "the stores grid's chain"
    );

    // A statement over the join, read on that grid, then kept and saved.
    win.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
    win.settle();
    win.type_text("SELECT * FROM joined");
    assert!(
        win.app.finish_typed_reads(Duration::from_secs(60)),
        "the statement's read did not finish"
    );
    assert_eq!(
        win.app.typed_said().as_deref(),
        Some("a SQL step"),
        "the statement's read was refused"
    );
    win.run(vec![press(egui::Key::Enter, command())]);
    win.settle();
    let kept: Vec<String> = win
        .app
        .chart_doc()
        .typed_steps()
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(kept.len(), 1, "the statement was not kept: {}", win.said());
    win.cmd_s();
    assert!(
        win.app.chart_doc().typed_steps().is_empty() && win.manifest().contains(&kept[0]),
        "the statement was saved: {}",
        win.said()
    );

    // The Save leaves the saved statement in front, previewed through the join and the filter.
    let deadline = Instant::now() + Duration::from_secs(60);
    while win
        .app
        .chart_doc()
        .grid_preview()
        .is_none_or(|p| p.is_reading())
    {
        assert!(
            Instant::now() < deadline,
            "the saved statement's preview never arrived: {}",
            win.said()
        );
        std::thread::sleep(Duration::from_millis(5));
        win.run(Vec::new());
    }
    let preview = win.app.chart_doc().grid_preview().expect("a preview");
    assert_eq!(
        preview.refusal().map(ToString::to_string),
        None,
        "the saved statement's preview was refused"
    );
    let page = preview.page().expect("the preview has a page");
    // Each order over 30 has its store, so the join keeps every row the filter keeps.
    assert_eq!(page.rows.len(), 50, "the page holds the filtered orders");
}

#[test]
fn the_spine_beside_a_tables_grid_names_a_saved_joins_table() {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores("cmd_s_join_on_the_spine", "orders");

    // A filter saved on the orders table's grid, and a join of it to stores, recorded through
    // arc as the join form records it. The join's model selects
    // `COLUMNS(stores.* EXCLUDE (store_id)) AS 'stores_\0'`, which Brightfield's own lineage
    // parser cannot read. The spine beside a table's grid is drawn from arc's reading of the
    // folder, which reads it, so the join's table has its own row rather than an unread
    // "statement 1".
    open_in_grid(&mut win, Selection::Dataset("orders".into()));
    win.app
        .chart_doc_mut()
        .apply_grid_view(brightfield_engine::RowsView {
            condition: Some("amount > 30".to_owned()),
            order: None,
        });
    win.settle();
    win.cmd_s();
    let filter = "orders_filtered_by_amount";
    assert!(
        win.manifest().contains(filter),
        "the filter was saved: {}",
        win.said()
    );
    let join = brightfield_shell::operation::StepRequest {
        long_name: "join-tables".to_owned(),
        on: Some(filter.to_owned()),
        reads: vec![("other".to_owned(), "stores".to_owned())],
        args: [("using".to_owned(), "store_id".to_owned())]
            .into_iter()
            .collect(),
    };
    brightfield_shell::operation::record_step(
        &Runner::at(env!("CARGO_BIN_EXE_brightfield-shell")),
        &win.dir(),
        "joined",
        &join,
    )
    .unwrap_or_else(|e| panic!("arc records the join: {e}"));

    // The stores table's grid, with the model's spine beside it.
    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    open_in_grid(&mut win, Selection::Dataset("stores".into()));
    win.settle();
    let rows: Vec<(String, String)> = win
        .app
        .model_spine_rows()
        .expect("the model pane holds a spine")
        .into_iter()
        .map(|r| (r.label, r.kind))
        .collect();
    assert!(
        rows.iter()
            .any(|(label, kind)| label == "joined" && kind == "table"),
        "the spine has a table row named for the join: {rows:?}"
    );
    assert!(
        !rows
            .iter()
            .any(|(label, _)| label.starts_with("statement ")),
        "no row stands in for the join's table as an unread statement: {rows:?}"
    );
    let drawn: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .map(|r| r.label.clone())
        .collect();
    assert!(
        drawn.iter().any(|label| label == "joined"),
        "the rail beside the grid draws the join's table: {drawn:?}"
    );
}

#[test]
fn a_saved_chart_that_will_not_read_opens_the_rows_on_their_dashboard_and_warns() {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores("cmd_s_unread_chart", "orders");
    let chart = brightfield_model::panel_capture::table_dashboard_file(&win.dir(), "orders");
    std::fs::create_dir_all(chart.parent().expect("a parent")).expect("dashboards/tables/");
    let broken = "data: [unclosed\n";
    std::fs::write(&chart, broken).expect("the broken chart writes");

    open_in_grid(&mut win, Selection::Dataset("orders".into()));

    assert_ne!(
        grid_chart(&win),
        Some(std::path::absolute(&chart).expect("an absolute path")),
        "the grid did not take the broken chart"
    );
    let chart_name = chart.display().to_string();
    assert!(
        win.app.notifications().iter().any(|n| n.title
            == "Could not read the saved chart for these rows"
            && n.body.as_deref().is_some_and(|b| b.contains(&chart_name))),
        "a warning names the chart file: {}",
        win.said()
    );
    assert_eq!(
        std::fs::read_to_string(&chart).expect("the chart reads"),
        broken,
        "the broken chart is left as it was"
    );
    assert!(
        win.app.back_to_model(),
        "the rows opened in the grid over the model: {}",
        win.said()
    );
}

#[test]
fn an_older_chart_that_will_not_read_is_the_file_the_warning_names() {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores("cmd_s_unread_older_chart", "orders");
    let older = brightfield_model::panel_capture::table_panel_file(&win.dir(), "orders");
    std::fs::create_dir_all(older.parent().expect("a parent")).expect("panels/tables/");
    std::fs::write(&older, "data: [unclosed\n").expect("the broken chart writes");

    open_in_grid(&mut win, Selection::Dataset("orders".into()));

    let older_name = older.display().to_string();
    assert!(
        win.app.notifications().iter().any(|n| n.title
            == "Could not read the saved chart for these rows"
            && n.body.as_deref().is_some_and(|b| b.contains(&older_name))),
        "the warning names the older file that was tried: {}",
        win.said()
    );
}

#[test]
fn a_table_named_as_its_protocol_keeps_its_chart_apart_from_the_protocols_panel() {
    use brightfield_render::model_scene::Selection;
    let name = "cmd_s_named_orders";
    let mut win = orders_and_stores(name, name);
    let own = brightfield_model::panel_capture::dashboard_file(&win.dir(), name);
    std::fs::create_dir_all(own.parent().expect("a parent")).expect("dashboards/");
    let own_text = "# the Protocol's own panel\n";
    std::fs::write(&own, own_text).expect("the Protocol's panel writes");
    let table_chart = std::path::absolute(brightfield_model::panel_capture::table_dashboard_file(
        &win.dir(),
        name,
    ))
    .expect("an absolute path");

    open_in_grid(&mut win, Selection::Dataset(name.into()));
    assert!(
        win.said().is_empty(),
        "the table's grid read nothing of the Protocol's panel: {}",
        win.said()
    );
    throw_a_log_scale(&mut win);
    win.cmd_s();

    assert!(
        !win.app.title().contains(UNSAVED_MARK),
        "Cmd+S saved the table's chart: {}",
        win.said()
    );
    win.assert_nothing_under_panels("on a table's chart");
    let saved = std::fs::read_to_string(&table_chart).expect("the table's chart is written");
    assert!(saved.contains("log"), "{saved}");
    assert_eq!(
        std::fs::read_to_string(&own).expect("the Protocol's panel reads"),
        own_text,
        "the Protocol's own panel is untouched"
    );

    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    open_in_grid(&mut win, Selection::Dataset(name.into()));
    assert_eq!(
        grid_chart(&win),
        Some(table_chart),
        "the table's grid opens its own saved chart"
    );
}

/// How a saved chart cannot be read: its YAML will not parse, or it parses and its marks read a
/// data source it does not define, so the engine will not load it.
#[derive(Clone, Copy, Debug)]
enum Unread {
    Unparseable,
    Unloadable,
}

/// A window over a folder Protocol named `name`, keeping chart versions in the scratch store, with
/// the orders table's saved chart made unreadable as `how` and its grid opened past it. Answers
/// the window and the chart file with the text it was left holding.
fn opened_past_an_unread_chart(name: &str, how: Unread) -> (Window, PathBuf, String) {
    use brightfield_render::model_scene::Selection;
    let mut win = orders_and_stores(name, "orders");
    win.app
        .set_history(Some(brightfield_protocol::HistoryStore::At(
            scratch().join("history"),
        )));
    let chart = std::path::absolute(brightfield_model::panel_capture::table_dashboard_file(
        &win.dir(),
        "orders",
    ))
    .expect("an absolute path");
    let broken = match how {
        Unread::Unparseable => "data: [unclosed\n".to_owned(),
        Unread::Unloadable => {
            // The dashboard the grid generates, with its marks reading a source it no longer has.
            open_in_grid(&mut win, Selection::Dataset("orders".into()));
            let generated = win
                .app
                .chart_doc()
                .spec_path
                .clone()
                .expect("the generated dashboard has a file");
            let text = std::fs::read_to_string(generated).expect("the generated dashboard reads");
            assert!(text.contains("from: \"opened\""), "{text}");
            assert!(win.app.back_to_model(), "{}", win.said());
            win.settle();
            text.replace("from: \"opened\"", "from: \"gone\"")
        }
    };
    std::fs::create_dir_all(chart.parent().expect("a parent")).expect("dashboards/tables/");
    std::fs::write(&chart, &broken).expect("the unread chart writes");

    open_in_grid(&mut win, Selection::Dataset("orders".into()));
    assert!(
        win.app.notifications().iter().any(|n| n.title
            == "Could not read the saved chart for these rows"
            && n.body
                .as_deref()
                .is_some_and(|b| b.contains("Saving replaces that file"))),
        "{how:?}: a warning says what Save will do: {}",
        win.said()
    );
    assert_ne!(
        grid_chart(&win),
        Some(chart.clone()),
        "{how:?}: not adopted"
    );
    (win, chart, broken)
}

/// The texts the scratch store holds for `chart`, oldest first, with their kinds.
fn versions_of(chart: &Path) -> Vec<(brightfield_protocol::chart_history::HistoryKind, String)> {
    let history =
        brightfield_protocol::chart_history::LocalHistory::at_root(scratch().join("history"));
    history
        .entries_for_file(chart)
        .expect("the chart's history lists")
        .into_iter()
        .map(|entry| {
            let text = history
                .read_for_file(chart, &entry.id)
                .expect("the version reads back");
            (entry.kind, text)
        })
        .collect()
}

#[test]
fn a_save_past_an_unread_chart_replaces_it_and_keeps_it_in_versions() {
    for (name, how) in [
        ("cmd_s_save_unparsed", Unread::Unparseable),
        ("cmd_s_save_unloaded", Unread::Unloadable),
    ] {
        let (mut win, chart, broken) = opened_past_an_unread_chart(name, how);
        throw_a_log_scale(&mut win);

        win.cmd_s();

        assert!(
            !win.app.title().contains(UNSAVED_MARK),
            "{how:?}: Cmd+S saved the chart: {}",
            win.said()
        );
        let saved = std::fs::read_to_string(&chart).expect("the chart reads");
        assert!(
            saved.contains("log")
                && !saved.contains("unclosed")
                && !saved.contains("from: \"gone\""),
            "{how:?}: the chart is the generated dashboard with the edit: {saved}"
        );
        brightfield_spec::parse_spec_path(&chart)
            .unwrap_or_else(|e| panic!("{how:?}: the saved chart parses: {e}"));
        assert!(
            versions_of(&chart).iter().any(|(_, text)| *text == broken),
            "{how:?}: Versions keeps the old chart"
        );
        assert_eq!(
            grid_chart(&win),
            Some(chart.clone()),
            "{how:?}: the grid now names the chart it saved"
        );
    }
}

#[test]
fn close_without_saving_past_an_unread_chart_closes_and_keeps_the_edit() {
    for (name, how) in [
        ("cmd_s_close_unparsed", Unread::Unparseable),
        ("cmd_s_close_unloaded", Unread::Unloadable),
    ] {
        let (mut win, chart, broken) = opened_past_an_unread_chart(name, how);
        throw_a_log_scale(&mut win);
        let before = versions_of(&chart).len();

        win.close_request();
        assert!(
            win.app.close_question().is_some(),
            "{how:?}: the close asks: {}",
            win.said()
        );
        win.run(vec![press(egui::Key::D, egui::Modifiers::NONE)]);
        win.settle();

        assert!(
            win.app.front_door_is_live(),
            "{how:?}: close without saving goes to the door: {}",
            win.said()
        );
        assert!(
            win.app.close_question().is_none(),
            "{how:?}: and asks no more"
        );
        let versions = versions_of(&chart);
        assert_eq!(versions.len(), before + 1, "{how:?}: one version is kept");
        let (kind, kept) = versions.last().expect("a newest version");
        assert_eq!(
            *kind,
            brightfield_protocol::chart_history::HistoryKind::Unsaved
        );
        assert!(
            kept.contains("log") && !kept.contains("unclosed") && !kept.contains("from: \"gone\""),
            "{how:?}: the version is the generated dashboard with the edit: {kept}"
        );
        assert_eq!(
            std::fs::read_to_string(&chart).expect("the chart reads"),
            broken,
            "{how:?}: no file is written"
        );
    }
}

#[test]
fn reopening_a_materialised_join_after_change_keys_rewrites_step_and_updates_rows() {
    use brightfield_ossie::Edit;
    use brightfield_render::model_scene::Selection;
    use brightfield_shell::model_inspector::ModelAction;

    let (mut win, join) = joined_grid("cmd_s_change_keys_rewrite");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("materialised join step");

    // Initial join on `store_id = store_id` matches all 60 order rows (store_id 1..=5).
    let count_matched = |dir: &Path, step: &str| -> i64 {
        let db = arc::spec::protocol_db_path(dir).expect("protocol db");
        let conn = duckdb::Connection::open_in_memory().expect("open duckdb");
        conn.execute_batch(&format!(
            "ATTACH '{}' AS __run (READ_ONLY); USE __run;",
            db.to_string_lossy().replace('\'', "''")
        ))
        .expect("attach db");
        conn.query_row(
            &format!("SELECT count(*) FROM \"{step}\" WHERE stores_city IS NOT NULL"),
            [],
            |r| r.get(0),
        )
        .expect("count matched rows")
    };
    assert_eq!(count_matched(&win.dir(), &step_name), 60);

    // Return to model and change the join key from `store_id` to `order_id`
    // (orders 1..=5 match stores.store_id 1..=5).
    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    let ctx = win.ctx.clone();
    win.app.perform_model_action(
        &ctx,
        ModelAction::Edit(Edit::ChangeKeys {
            relationship: join.clone(),
            from_columns: vec!["order_id".to_string()],
            to_columns: vec!["store_id".to_string()],
        }),
    );
    win.settle();

    // Reopen the relationship: the stale materialised step must be rewritten in place
    // rather than opening stale rows from the old `store_id` key.
    open_in_grid(&mut win, Selection::Relationship(join.clone()));
    let header = brightfield_shell::join_sync::header_from_recorded_step(&win.dir(), &step_name)
        .expect("recorded step header");
    assert_eq!(header.left_columns, vec!["order_id"]);
    assert_eq!(header.right_columns, vec!["store_id"]);
    assert_eq!(
        count_matched(&win.dir(), &step_name),
        5,
        "reopened join rows must reflect the updated order_id = store_id keys"
    );
}

#[test]
fn dropping_a_materialised_join_removes_its_unshared_step_from_manifest() {
    use brightfield_shell::model_inspector::ModelAction;

    let (mut win, join) = joined_grid("cmd_s_drop_materialised_join");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("materialised join step");
    assert!(
        win.manifest().contains(&step_name),
        "materialised join step is initially in arcform.yaml"
    );

    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    // Advance past any toast so the bottom-right Drop button in the Model
    // workbench is unobstructed, dock the join workbench, click Drop, then
    // confirm `Also remove step <step_name>` (non-workbench `ModelAction::Drop`
    // intentionally keeps the Protocol step on disk).
    win.time += 15.0;
    let ctx = win.ctx.clone();
    win.app
        .perform_model_action(&ctx, ModelAction::InspectJoin(join));
    win.settle();
    let drop_rect = win
        .app
        .join_workbench_drawn()
        .and_then(|d| {
            d.action_buttons
                .iter()
                .find(|(label, _)| label == "Drop")
                .map(|(_, r)| *r)
        })
        .expect("Drop button drew in Model workbench");
    win.click(drop_rect.center());

    let confirm_label = format!("Also remove step {step_name}");
    let mut confirm_pos = None;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(win.time + 1.0),
        ..Default::default()
    };
    let _ = win.ctx.run_ui(raw, |ui| {
        win.app.draw(ui);
        confirm_pos = brightfield_shell::text_ink::frame_text(ui.ctx())
            .into_iter()
            .rev()
            .find(|t| t.text.contains(&confirm_label))
            .map(|t| t.visible.center());
    });
    let confirm_pos =
        confirm_pos.unwrap_or_else(|| panic!("expected confirmation button {confirm_label:?}"));
    win.click(confirm_pos);

    let manifest = arc::spec::Manifest::load(&win.dir()).expect("manifest loads after drop");
    assert!(
        !manifest.top_level_steps().iter().any(|s| s.name == step_name),
        "dropping a materialised join and confirming step removal must remove its unshared step {step_name} from arcform.yaml"
    );
}

#[test]
fn opening_a_materialised_join_falls_back_to_legacy_join_dashboard_file() {
    use brightfield_render::model_scene::Selection;

    let (mut win, join) = joined_grid("cmd_s_legacy_join_chart");
    let step_name = win
        .app
        .model_pane()
        .and_then(|p| p.model.relationships.iter().find(|r| r.name == join))
        .and_then(|r| r.meta.materialised_step.clone())
        .expect("materialised join step");

    // Save a real edited dashboard for the join, then move it to the legacy
    // `dashboards/joins/<join>.yaml` path so `dashboards/tables/<step>.yaml` is absent.
    throw_a_log_scale(&mut win);
    win.cmd_s();
    let table_dash = brightfield_model::panel_capture::table_dashboard_file(&win.dir(), &step_name);
    let legacy = brightfield_model::panel_capture::join_dashboard_file(&win.dir(), &join);
    std::fs::create_dir_all(legacy.parent().expect("joins dir")).expect("mkdir joins");
    std::fs::rename(&table_dash, &legacy).expect("move saved dashboard to legacy joins path");
    assert!(!table_dash.exists());

    assert!(win.app.back_to_model(), "{}", win.said());
    win.settle();
    open_in_grid(&mut win, Selection::Relationship(join));
    assert_eq!(
        win.app
            .chart_doc()
            .spec_path
            .as_deref()
            .map(|p| std::path::absolute(p).unwrap()),
        Some(std::path::absolute(&legacy).unwrap()),
        "opening a materialised join falls back to a legacy dashboards/joins/<rel>.yaml chart"
    );
}
