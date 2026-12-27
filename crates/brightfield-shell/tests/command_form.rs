//! End-to-end window tests for the command form, which adds a `command:` step
//! to a Protocol: a line of shell arc runs when the Protocol does.
//!
//! The form is found from the palette, filled, kept as a step not yet saved,
//! saved into the Protocol file and run, over a trusted Protocol folder and
//! over a data file's Protocol. The commands the tests run are `mkdir` and
//! `cp`, which arc lets a step start without naming them.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_protocol::contract::Outcome;
use brightfield_shell::command_form::{
    CommandDraft, ADD_COMMAND_VERB, COMMAND_TITLE, NEEDS_A_COMMAND, NOTICE, PROGRAMS_HINT,
};
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::protocol::{SpineMarker, OFFLINE_VAR};
use brightfield_shell::run::arc_with_args;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};
use crate::support::operations::OpWindow;

const SAMPLE: &str = "california_housing_sample.csv";
const RUN_PATIENCE: Duration = Duration::from_secs(180);

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root = std::env::temp_dir().join(format!("bf-command-form-{}", std::process::id()));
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

/// A window over a trusted Protocol folder, keeping a history.
struct FolderWindow {
    app: MeridianApp,
    ctx: egui::Context,
    time: f64,
    last_text: Vec<String>,
}

impl FolderWindow {
    fn on(dir: &Path, history: &Path) -> Self {
        use_own_preview_gate_on_this_thread();
        let mut win = Self {
            app: MeridianApp::headless_with_layout(Boot::empty(), default_layout(), Mode::Light)
                .running_with(Some(runner()))
                .keeping_history(Some(brightfield_protocol::HistoryStore::At(
                    history.to_path_buf(),
                ))),
            ctx: egui::Context::default(),
            time: 0.0,
            last_text: Vec::new(),
        };
        win.settle();
        let ctx = win.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        win.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        win.settle();
        win
    }

    fn run(&mut self, events: Vec<egui::Event>) {
        self.run_after(1.0, events);
    }

    /// Draw one frame `seconds` after the last.
    fn run_after(&mut self, seconds: f64, events: Vec<egui::Event>) {
        self.time += seconds;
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
                egui::vec2(1440.0, 1600.0),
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
        self.last_text = texts.into_iter().map(|(_, text)| text).collect();
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.run(Vec::new());
        }
    }

    fn draws(&self, needle: &str) -> bool {
        self.last_text.iter().any(|text| text == needle)
    }

    /// Find the command titled `title` in the palette and start it.
    fn start_from_palette(&mut self, title: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(title.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.settle();
    }

    /// Change the open form's draft, as an edit of its fields does.
    fn fill(&mut self, edit: impl FnOnce(&mut CommandDraft)) {
        let making = self.app.making_command_mut().expect("the form is open");
        edit(&mut making.draft);
        making.revalidate();
        self.settle();
    }

    fn keep(&mut self) {
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    /// Click the spine's row for `step`, which opens the step in the canvas.
    fn click_step_row(&mut self, step: &str) {
        if self.app.spine_width() == brightfield_shell::spine::SpineWidth::Thin {
            self.run(vec![press(
                egui::Key::B,
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            )]);
            self.settle();
        }
        let row = self
            .app
            .spine_rows()
            .iter()
            .find(|r| r.matches_step(step))
            .cloned()
            .unwrap_or_else(|| panic!("no spine row for {step}"));
        let at = row
            .step_rect
            .unwrap_or_else(|| panic!("no place to click for {step}: {row:?}"))
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // A press and its release a second apart are a hold and not a click.
        let frame = 1.0 / 60.0;
        self.run_after(frame, vec![egui::Event::PointerMoved(at)]);
        self.run_after(frame, vec![button(true)]);
        self.run_after(frame, vec![button(false)]);
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn said(&self) -> String {
        let banners = self
            .app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ");
        format!("{:?}; {banners}", self.app.operation_said())
    }

    /// Run the Protocol and draw frames until `produced` is written and no run
    /// is left outstanding.
    fn run_until_written(&mut self, produced: &Path) {
        let ctx = self.ctx.clone();
        assert!(
            self.app.run_protocol(&ctx),
            "Run started a run: {}",
            self.said()
        );
        let deadline = Instant::now() + RUN_PATIENCE;
        loop {
            self.run(Vec::new());
            if produced.is_file() && !self.app.run_outstanding() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the run did not write {}: outcome {:?}; {}",
                produced.display(),
                self.app.protocol_model().run().map(|r| r.outcome),
                self.said()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        self.settle();
    }
}

fn write(dir: &Path, relative: &str, contents: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("the folder");
    std::fs::write(path, contents).expect("the file");
}

/// A trusted Protocol folder with one SQL step and a data file a command can
/// copy.
fn protocol_folder(dir: &Path, name: &str) {
    write(
        dir,
        "models/base.sql",
        "CREATE OR REPLACE TABLE base AS SELECT 1 AS id, 'alpha' AS label;\n",
    );
    write(dir, "input.csv", "id,label\n1,alpha\n");
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        format!("name: {name}\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n"),
    )
    .expect("arcform.yaml");
    trust::Store::current()
        .trust(dir)
        .expect("trust the folder");
}

/// The step named `name` in the Protocol file of `dir`, as YAML.
fn saved_step(dir: &Path, name: &str) -> serde_yaml::Value {
    let manifest =
        std::fs::read_to_string(dir.join(arc::spec::MANIFEST_FILENAME)).expect("the Protocol file");
    let saved: serde_yaml::Value =
        serde_yaml::from_str(&manifest).expect("the Protocol file is YAML");
    saved["steps"]
        .as_sequence()
        .and_then(|steps| steps.iter().find(|s| s["name"].as_str() == Some(name)))
        .cloned()
        .unwrap_or_else(|| panic!("the saved step {name}:\n{manifest}"))
}

fn names(list: &str) -> serde_yaml::Value {
    serde_yaml::from_str(list).expect("yaml")
}

/// Over a trusted Protocol folder the form is found from the palette by its
/// title, kept as a step not yet saved, saved into the Protocol file with the
/// rest of the file as it was, and run, which writes the file the command
/// copies.
#[test]
fn the_command_form_is_found_from_the_palette_kept_saved_and_run() {
    let (_held, root) = isolate("found_kept_saved_and_run");
    let proto = root.join("proto");
    protocol_folder(&proto, "found_kept_saved_and_run");
    let produced = proto.join("build/copy.csv");
    let line = "mkdir -p build && cp input.csv build/copy.csv";

    let mut win = FolderWindow::on(&proto, &root.join("history"));
    assert!(win.app.making_command().is_none());
    win.start_from_palette(COMMAND_TITLE);
    {
        let making = win
            .app
            .making_command()
            .unwrap_or_else(|| panic!("the palette opened the form: {}", win.said()));
        assert_eq!(making.draft.name, "run_command");
        assert_eq!(making.corrects, None);
        assert!(!making.can_keep(), "a blank command is not kept");
    }
    assert!(win.draws(COMMAND_TITLE), "{:?}", win.last_text);
    assert!(win.draws(NOTICE), "{:?}", win.last_text);
    assert!(
        win.draws(PROGRAMS_HINT),
        "the hint under the programs is drawn: {:?}",
        win.last_text
    );

    win.fill(|draft| {
        draft.name = "copy_input".to_string();
        draft.description = "Copy the input beside the build".to_string();
        draft.command = line.to_string();
        draft.reads = vec!["input.csv".to_string()];
        draft.produces = vec!["build/copy.csv".to_string()];
    });
    assert!(
        win.app
            .making_command()
            .is_some_and(brightfield_shell::command_form::MakingCommand::can_keep),
        "{}",
        win.said()
    );

    let before = std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
        .expect("the Protocol file");
    win.keep();
    assert!(
        win.app.making_command().is_none(),
        "the form was kept: {}",
        win.said()
    );
    let kept = win.app.chart_doc().typed_steps().to_vec();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "copy_input");
    assert_eq!(
        kept[0].command.as_ref().map(|c| c.command.as_str()),
        Some(line)
    );
    assert_eq!(
        std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
            .expect("the Protocol file"),
        before,
        "keeping writes nothing"
    );

    // The kept step is on the spine, marked not recorded, with the file it
    // produces, and the inspector's facts hold its line.
    let spine = win.app.protocol_model().spine();
    let step_row = spine
        .iter()
        .find(|r| r.step_id() == Some("copy_input"))
        .unwrap_or_else(|| panic!("the kept step is on the spine: {spine:?}"));
    assert_eq!(step_row.marker, SpineMarker::Unrecorded);
    let graph = win.app.protocol_model().displayed_graph();
    let out = graph
        .nodes
        .values()
        .find(|n| n.label == "build/copy.csv")
        .expect("the file the command produces is on the graph");
    assert_eq!(out.step.as_deref(), Some("copy_input"));
    assert!(
        graph
            .edges
            .iter()
            .any(|e| e.to == out.id && e.via.as_deref() == Some("copy_input")),
        "what it reads is joined to what it produces: {:?}",
        graph.edges
    );
    let facts = win
        .app
        .protocol_model()
        .step_facts(&"copy_input".to_string())
        .expect("the kept step has facts");
    assert_eq!(facts.kind, "command");
    assert_eq!(facts.command.as_deref(), Some(line));
    assert!(win.app.has_unsaved_work());

    win.cmd_s();
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "Save recorded the step: {}",
        win.said()
    );
    let after = std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
        .expect("the Protocol file");
    assert!(
        after.starts_with(&before),
        "the step is appended and the rest is as it was:\n{after}"
    );
    let step = saved_step(&proto, "copy_input");
    assert_eq!(step["command"].as_str(), Some(line));
    assert_eq!(
        step["description"].as_str(),
        Some("Copy the input beside the build")
    );
    assert_eq!(step["depends_on"], names("[input.csv]"));
    assert_eq!(step["produces"], names("[build/copy.csv]"));
    assert!(step.get("preconditions").is_none(), "no program was named");
    assert!(step.get("output").is_none(), "no output was kept");
    let facts = win
        .app
        .protocol_model()
        .step_facts(&"copy_input".to_string())
        .expect("the saved step has facts");
    assert_eq!(facts.command.as_deref(), Some(line));

    assert!(!produced.exists(), "no run has copied the file yet");
    win.run_until_written(&produced);
    let run = win.app.protocol_model().run();
    assert!(
        run.is_some_and(|r| r.outcome == Outcome::Success),
        "the run succeeded: {:?}; {}",
        run.map(|r| r.outcome),
        win.said()
    );
    assert_eq!(
        std::fs::read_to_string(&produced).expect("the copy"),
        "id,label\n1,alpha\n"
    );
}

/// A kept command step opened from its row is drawn as its summary, with no
/// SQL to edit: no SQL buffer is made for it, SQL typed for the step is not
/// taken, and Save writes the step as the command it was kept as.
#[test]
fn a_kept_command_step_opens_as_its_summary_with_no_sql_to_edit() {
    let (_held, root) = isolate("kept_opens_as_summary");
    let proto = root.join("proto");
    protocol_folder(&proto, "kept_opens_as_summary");
    let line = "mkdir -p build && cp input.csv build/copy.csv";

    let mut win = FolderWindow::on(&proto, &root.join("history"));
    win.start_from_palette(COMMAND_TITLE);
    win.fill(|draft| {
        draft.name = "copy_input".to_string();
        draft.command = line.to_string();
        draft.reads = vec!["input.csv".to_string()];
        draft.produces = vec!["build/copy.csv".to_string()];
    });
    win.keep();
    assert!(
        win.app.making_command().is_none(),
        "the form was kept: {}",
        win.said()
    );

    win.click_step_row("copy_input");
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.step.as_deref(), Some("copy_input"), "{}", win.said());
    assert!(snap.buffer.is_none(), "no SQL is held: {:?}", snap.buffer);
    assert!(win.app.step_sql_buffer("copy_input").is_none());
    assert!(
        win.last_text
            .iter()
            .any(|text| text == "copy_input \u{b7} command"),
        "the step is drawn as a command: {:?}",
        win.last_text
    );

    // SQL typed for the step, as the editor would type it, has no buffer to land in.
    let ctx = win.ctx.clone();
    win.app
        .set_step_sql_text(&ctx, "copy_input", "SELECT 1 AS n");
    win.settle();
    assert!(win.app.step_sql_buffer("copy_input").is_none());
    let kept = win.app.chart_doc().typed_steps().to_vec();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        kept[0].command.as_ref().map(|c| c.command.as_str()),
        Some(line)
    );

    win.cmd_s();
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "Save recorded the step: {}",
        win.said()
    );
    let step = saved_step(&proto, "copy_input");
    assert_eq!(step["command"].as_str(), Some(line), "{step:?}");
    assert!(step.get("sql").is_none(), "{step:?}");
}

/// Open the form over a data file's Protocol through the chart palette.
fn open_form(win: &mut OpWindow) {
    win.palette(ADD_COMMAND_VERB);
    assert!(
        win.app.making_command().is_some(),
        "the palette opened the form: {:?}",
        win.said()
    );
}

fn fill(win: &mut OpWindow, edit: impl FnOnce(&mut CommandDraft)) {
    let making = win.app.making_command_mut().expect("the form is open");
    edit(&mut making.draft);
    making.revalidate();
    win.settle();
}

fn keep(win: &mut OpWindow) {
    win.key_with(egui::Key::Enter, egui::Modifiers::COMMAND);
    win.settle();
}

/// A data file's Protocol takes a command step, runs it, opens again with it,
/// and takes one more step after it.
#[test]
fn a_data_files_protocol_keeps_a_command_step_reopens_and_saves_one_more() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_form(&mut win);
    fill(&mut win, |draft| {
        draft.name = "copy_sample".to_string();
        draft.command = format!("mkdir -p build && cp {SAMPLE} build/copy.csv");
        draft.reads = vec![SAMPLE.to_string()];
        draft.produces = vec!["build/copy.csv".to_string()];
    });
    keep(&mut win);
    assert!(
        win.app.making_command().is_none(),
        "the form was kept: {:?}",
        win.said()
    );
    assert!(
        win.said()
            .is_some_and(|said| said.starts_with("Kept copy_sample")),
        "{:?}",
        win.said()
    );
    let spine = win.app.protocol_model().spine();
    assert!(
        spine
            .iter()
            .any(|r| r.step_id() == Some("copy_sample") && r.marker == SpineMarker::Unrecorded),
        "the kept step is on the spine, not recorded: {spine:?}"
    );

    win.save().expect("Save records the command step");
    assert!(win.kept().is_empty(), "the step is recorded");
    assert_eq!(
        win.manifest_steps().last().map(String::as_str),
        Some("copy_sample")
    );
    let run = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run.succeeded,
        "arc runs the recorded command:\nstdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(win.dir().join("build/copy.csv").is_file());

    // The saved Protocol opens again as the data file's own, the step on its
    // spine, and a second command step is saved after the first.
    let mut again = win.reopen();
    assert!(
        again.app.protocol_model().folder_refused().is_none(),
        "the Protocol holding a command step opens: {:?}",
        again.app.protocol_model().folder_refused()
    );
    let spine = again.app.protocol_model().spine();
    assert!(
        spine.iter().any(|r| r.step_id() == Some("copy_sample")),
        "the recorded command step is on the spine: {spine:?}"
    );
    open_form(&mut again);
    fill(&mut again, |draft| {
        draft.name = "copy_again".to_string();
        draft.command = "cp build/copy.csv build/second.csv".to_string();
        draft.reads = vec!["build/copy.csv".to_string()];
        draft.produces = vec!["build/second.csv".to_string()];
    });
    keep(&mut again);
    assert!(
        again.app.making_command().is_none(),
        "the second form was kept: {:?}",
        again.said()
    );
    again.save().expect("a later Save records one more step");
    let steps = again.manifest_steps();
    assert_eq!(
        &steps[steps.len() - 2..],
        ["copy_sample".to_string(), "copy_again".to_string()],
        "{steps:?}"
    );
    let run = arc_with_args(&runner(), again.dir(), &["run"]);
    assert!(
        run.succeeded,
        "arc runs both commands:\nstdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(again.dir().join("build/second.csv").is_file());
}

/// A program named under the programs the command uses is written as a `tool:`
/// precondition of the step, known by its file's contents, what the command
/// prints is kept under the name given, and arc runs the saved step.
#[test]
fn a_program_named_is_saved_as_the_steps_tool_precondition() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_form(&mut win);
    fill(&mut win, |draft| {
        draft.name = "count_lines".to_string();
        draft.command = format!("wc -l {SAMPLE}");
        draft.reads = vec![SAMPLE.to_string()];
        draft.programs = vec!["wc".to_string()];
        draft.keep_output = true;
        draft.output = "line_count".to_string();
    });
    keep(&mut win);
    assert!(
        win.app.making_command().is_none(),
        "the form was kept: {:?}",
        win.said()
    );
    win.save().expect("Save records the command step");
    let step = saved_step(win.dir(), "count_lines");
    let tools = step["preconditions"]
        .as_sequence()
        .unwrap_or_else(|| panic!("the step declares its programs: {step:?}"));
    assert_eq!(tools.len(), 1, "{step:?}");
    assert_eq!(tools[0]["tool"]["name"].as_str(), Some("wc"), "{step:?}");
    assert_eq!(
        tools[0]["tool"]["contents"].as_bool(),
        Some(true),
        "the program is known by its file's contents: {step:?}"
    );
    assert!(
        tools[0]["tool"].get("version").is_none(),
        "no version question is asked, which wc does not answer on a Mac: {step:?}"
    );
    assert_eq!(step["output"].as_str(), Some("line_count"), "{step:?}");

    // arc runs the saved step: it finds wc, hashes it and runs the line.
    let run = arc_with_args(&runner(), win.dir(), &["run"]);
    assert!(
        run.succeeded,
        "arc runs the command:\nstdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
}

/// A blank command stops Keep: the form stays open and says what it needs,
/// and no step is kept.
#[test]
fn a_blank_command_stops_keep() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_form(&mut win);
    keep(&mut win);
    assert!(
        win.app.making_command().is_some(),
        "the form stays open on a blank command"
    );
    assert_eq!(win.said().as_deref(), Some(NEEDS_A_COMMAND));
    assert!(win.kept().is_empty());

    // Esc closes the form, and nothing is kept.
    win.key(egui::Key::Escape);
    win.settle();
    assert!(win.app.making_command().is_none(), "Esc closed the form");
    assert!(win.kept().is_empty());
}

/// The hint under the programs is drawn in the form, in the words the
/// constant holds.
#[test]
fn the_programs_hint_is_drawn_in_the_form() {
    let mut win = OpWindow::on_copy_of(SAMPLE).with_height(1600.0);
    open_form(&mut win);
    win.settle();
    for words in [COMMAND_TITLE, NOTICE, PROGRAMS_HINT] {
        assert!(
            win.texts.iter().any(|t| t == words),
            "the form draws {words:?}: {:?}",
            win.texts
        );
    }
    assert!(
        PROGRAMS_HINT.starts_with("Name each program the command starts"),
        "{PROGRAMS_HINT}"
    );
}

/// `remove-step` takes a kept command step back before it is saved.
#[test]
fn remove_step_takes_a_kept_command_step_back() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_form(&mut win);
    fill(&mut win, |draft| {
        draft.name = "copy_sample".to_string();
        draft.command = format!("mkdir -p build && cp {SAMPLE} build/copy.csv");
        draft.produces = vec!["build/copy.csv".to_string()];
    });
    keep(&mut win);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());

    win.select_made_by("copy_sample");
    assert_eq!(
        win.app
            .protocol_model()
            .removable_step()
            .map(String::as_str),
        Some("copy_sample")
    );
    win.d_d();
    assert!(win.kept().is_empty(), "remove-step took the kept step back");
    let spine = win.app.protocol_model().spine();
    assert!(
        !spine.iter().any(|r| r.step_id() == Some("copy_sample")),
        "the step left the spine: {spine:?}"
    );
    assert!(
        !win.dir().join("arcform.yaml").exists()
            || !win.manifest_steps().contains(&"copy_sample".to_string()),
        "nothing of the step was written"
    );
}

/// Starting the command again over a kept command step selected on the spine
/// opens the form on that step, to correct it under the name it has.
#[test]
fn the_command_over_a_kept_step_corrects_it_in_place() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    open_form(&mut win);
    fill(&mut win, |draft| {
        draft.name = "copy_sample".to_string();
        draft.command = format!("mkdir -p build && cp {SAMPLE} build/copy.csv");
        draft.produces = vec!["build/copy.csv".to_string()];
    });
    keep(&mut win);
    assert_eq!(win.kept().len(), 1, "{:?}", win.said());

    win.select_made_by("copy_sample");
    let ctx = win.ctx.clone();
    assert!(win.app.start_command_form(&ctx), "{:?}", win.said());
    win.settle();
    assert_eq!(
        win.app
            .making_command()
            .and_then(|making| making.corrects.clone())
            .as_deref(),
        Some("copy_sample")
    );
    fill(&mut win, |draft| {
        draft.command = format!("mkdir -p build && cp {SAMPLE} build/other.csv");
        draft.produces = vec!["build/other.csv".to_string()];
    });
    keep(&mut win);
    assert!(
        win.app.making_command().is_none(),
        "the correction was kept: {:?}",
        win.said()
    );
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "the step was corrected, not added again");
    assert_eq!(
        kept[0]
            .command
            .as_ref()
            .map(CommandDraft::declared_produces),
        Some(vec!["build/other.csv".to_string()])
    );
}
