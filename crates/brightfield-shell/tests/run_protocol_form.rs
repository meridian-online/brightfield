//! End-to-end window tests for the form that adds a step running another
//! Protocol (`run_protocol@1`).
//!
//! The form is found from the palette, the other Protocol is chosen from its
//! chip, and the rows the form then draws are the parameter, the input and
//! the output that Protocol's file declares. The step is kept, saved and run.
//! No stand-in runs here: arc starts the other Protocol's run from the binary
//! the window runs Protocols with, and that run is two SQL steps on the pinned
//! DuckDB, so the file the test reads at the end is one that run wrote.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_protocol::contract::Outcome;
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::operator_ui::run_protocol;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(180);

/// Where the step under test lands the other Protocol's output, relative to
/// the folder of the Protocol that holds the step.
const LANDED: &str = "build/from_child.csv";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root =
            std::env::temp_dir().join(format!("bf-run-protocol-form-{}", std::process::id()));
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
                egui::vec2(1440.0, 1200.0),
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

    fn draws(&self, needle: &str) -> bool {
        self.last_text.iter().any(|(_, text)| text == needle)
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

    fn open_protocol(&mut self, dir: &Path) {
        let ctx = self.ctx.clone();
        let manifest = dir.join(arc::spec::MANIFEST_FILENAME);
        self.app
            .open_protocol_path(&ctx, &manifest.to_string_lossy());
        self.settle();
    }

    fn wait_for_operator_form(&mut self) {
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

    /// Find the command titled `title` in the palette and start it.
    fn start_from_palette(&mut self, title: &str) {
        self.run(vec![press(egui::Key::Space, egui::Modifiers::NONE)]);
        self.settle();
        assert_eq!(self.app.open_overlay(), Some("palette"));
        self.run(vec![egui::Event::Text(title.to_string())]);
        self.settle();
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.wait_for_operator_form();
    }

    fn with_text(&self, key: &str) -> Option<String> {
        self.app
            .making_operator()
            .and_then(|m| m.draft.with.get(key))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    }

    /// Change the draft as a field of the form does, then check it again.
    fn edit(
        &mut self,
        change: impl FnOnce(&mut brightfield_shell::operator_ui::OperatorDraft, &Path),
    ) {
        let making = self.app.making_operator_mut().expect("the form is open");
        let dir = making
            .protocol_dir
            .clone()
            .expect("the form knows the Protocol's folder");
        change(&mut making.draft, &dir);
        making.revalidate();
        self.settle();
    }

    fn count(&self, needle: &str) -> usize {
        self.last_text
            .iter()
            .filter(|(_, text)| text == needle)
            .count()
    }

    fn can_keep(&self) -> bool {
        self.app
            .making_operator()
            .is_some_and(brightfield_shell::operator_form::MakingOperator::can_keep)
    }

    fn first_fault(&self) -> Option<String> {
        self.app
            .making_operator()
            .and_then(brightfield_shell::operator_form::MakingOperator::first_fault)
    }

    fn faults_under(&self, key: &str) -> Vec<String> {
        self.app
            .making_operator()
            .map(|m| m.faults_for_path(key))
            .unwrap_or_default()
    }

    fn keep(&mut self) {
        self.run(vec![press(egui::Key::Enter, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn cmd_s(&mut self) {
        self.run(vec![press(egui::Key::S, egui::Modifiers::COMMAND)]);
        self.settle();
    }

    fn said(&self) -> String {
        self.app
            .notifications()
            .iter()
            .map(|n| format!("{}: {}", n.title, n.body.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("; ")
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

/// A trusted Protocol folder with one SQL step and a data file a step can
/// hand to another Protocol.
fn parent_protocol(dir: &Path, name: &str) {
    write(
        dir,
        "models/base.sql",
        "CREATE OR REPLACE TABLE base AS SELECT 1 AS id, 'alpha' AS label;\n",
    );
    write(dir, "input.csv", "id,label\n1,alpha\n2,beta\n");
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        format!("name: {name}\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n"),
    )
    .expect("arcform.yaml");
    trust::Store::current()
        .trust(dir)
        .expect("trust the folder");
}

/// A Protocol folder that declares one parameter with a default, one required
/// input file and one output file, and writes the output from the two: each
/// row of the input, its label led by the parameter's value.
fn child_protocol(dir: &Path) {
    write(
        dir,
        arc::spec::MANIFEST_FILENAME,
        "\
name: labelled
params:
  tag:
    default: v0
inputs:
  src_csv:
    path: build/in.csv
outputs:
  - build/out.csv
steps:
  - name: load_src
    sql: models/load_src.sql
  - name: export_out
    sql: models/export_out.sql
",
    );
    write(
        dir,
        "models/load_src.sql",
        "CREATE OR REPLACE TABLE src_tbl AS SELECT id, label FROM read_csv('build/in.csv', all_varchar = true);\n",
    );
    write(
        dir,
        "models/export_out.sql",
        "COPY (SELECT id, getenv('ARC_PARAM_TAG') || ':' || label AS labelled FROM src_tbl ORDER BY id) TO 'build/out.csv' (FORMAT csv, HEADER);\n",
    );
}

/// A folder that holds a Protocol file and nothing a run needs, for the chips.
fn bare_protocol(dir: &Path, name: &str) {
    write(
        dir,
        arc::spec::MANIFEST_FILENAME,
        &format!("name: {name}\nsteps: []\n"),
    );
}

#[test]
fn a_step_that_runs_another_protocol_is_found_filled_kept_saved_and_run() {
    let (_held, root) = isolate("run_another_protocol");
    let proto = root.join("proto");
    parent_protocol(&proto, "run_another_protocol");
    child_protocol(&root.join("child"));
    bare_protocol(&proto.join("checks"), "checks");
    let landed = proto.join(LANDED);
    let needs_input = "The Protocol labelled needs a file for its input src_csv.";

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    win.start_from_palette("Run a reusable Protocol");

    // The form opens with no Protocol chosen, and offers the folder inside
    // this Protocol's folder and the one beside it that hold a Protocol.
    {
        let making = win.app.making_operator().expect("the form is open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, "run_protocol@1");
        assert!(making.draft.with.is_empty(), "{:?}", making.draft.with);
    }
    assert!(
        win.draws("./checks"),
        "a chip for the folder inside: {:?}",
        win.last_text
    );
    assert!(!win.draws("src_csv"), "no Protocol is chosen yet");

    // Choosing the Protocol beside this one draws what it declares: its
    // input, its parameter and its output, the output at its own path.
    let chip = win
        .text_pos("../child")
        .unwrap_or_else(|| panic!("a chip for ../child: {:?}", win.last_text));
    win.click(chip);
    assert_eq!(win.with_text("protocol").as_deref(), Some("../child"));
    assert_eq!(
        win.app
            .making_operator()
            .map(|m| m.draft.step_name.as_str()),
        Some("run_child")
    );
    assert_eq!(
        win.app
            .making_operator()
            .and_then(|m| m.draft.with.get("outputs").cloned()),
        Some(serde_json::json!({"build/out.csv": "build/out.csv"})),
        "the declared output lands at its own path"
    );
    for drawn in ["src_csv", "file, required", "tag", needs_input] {
        assert!(win.draws(drawn), "{drawn} is drawn: {:?}", win.last_text);
    }
    assert_eq!(
        win.count("+ Add entry"),
        0,
        "the declared rows take the place of the tables of names: {:?}",
        win.last_text
    );

    // The required input stops Keep until its row is filled.
    assert_eq!(win.faults_under("inputs"), vec![needs_input.to_string()]);
    assert!(!win.can_keep());
    win.keep();
    assert!(
        win.app.making_operator().is_some(),
        "a step with no file for a required input is not kept"
    );
    win.edit(|draft, _| run_protocol::set_entry(draft, "inputs", "src_csv", "input.csv"));
    assert!(win.faults_under("inputs").is_empty());
    assert!(!win.draws(needs_input));
    assert!(win.can_keep(), "{:?}", win.first_fault());

    // A name the other Protocol does not declare stops Keep too.
    win.edit(|draft, _| run_protocol::set_entry(draft, "params", "month", "12"));
    assert_eq!(
        win.faults_under("params"),
        vec!["The Protocol labelled has no parameter called month.".to_string()]
    );
    assert!(!win.can_keep());
    win.edit(|draft, _| run_protocol::set_entry(draft, "params", "month", ""));
    assert!(win.can_keep(), "{:?}", win.first_fault());

    // The parameter's row, and another place for the output to land.
    win.edit(|draft, _| {
        run_protocol::set_entry(draft, "params", "tag", "north");
        run_protocol::set_entry(draft, "outputs", "build/out.csv", LANDED);
    });
    assert!(win.can_keep(), "{:?}", win.first_fault());

    win.keep();
    assert!(
        win.app.making_operator().is_none(),
        "the valid form was kept: {:?}",
        win.app.operation_said()
    );
    let kept = win.app.chart_doc().typed_steps();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "run_child");
    assert_eq!(
        kept[0].operator.as_ref().map(|o| o.op_ref.as_str()),
        Some("run_protocol@1")
    );

    win.cmd_s();
    let manifest = std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
        .expect("the Protocol file");
    let saved: serde_yaml::Value =
        serde_yaml::from_str(&manifest).expect("the Protocol file is YAML");
    let step = saved["steps"]
        .as_sequence()
        .and_then(|steps| {
            steps
                .iter()
                .find(|s| s["name"].as_str() == Some("run_child"))
        })
        .unwrap_or_else(|| panic!("the saved step run_child:\n{manifest}"));
    assert_eq!(step["op"].as_str(), Some("run_protocol@1"), "{manifest}");
    let with = &step["with"];
    assert_eq!(with["protocol"].as_str(), Some("../child"), "{manifest}");
    assert_eq!(with["params"]["tag"].as_str(), Some("north"), "{manifest}");
    assert_eq!(
        with["inputs"]["src_csv"].as_str(),
        Some("input.csv"),
        "{manifest}"
    );
    assert_eq!(
        with["outputs"]["build/out.csv"].as_str(),
        Some(LANDED),
        "{manifest}"
    );
    for (key, entries) in [("params", 1), ("inputs", 1), ("outputs", 1)] {
        assert_eq!(
            with[key].as_mapping().map(serde_yaml::Mapping::len),
            Some(entries),
            "{key} holds the filled rows and no other: {manifest}"
        );
    }

    // Nothing has run the step yet, and the other Protocol's run is what
    // writes this file.
    assert!(!landed.exists(), "no run has started yet");
    win.run_until_written(&landed);

    let run = win.app.protocol_model().run();
    assert!(
        run.is_some_and(|r| r.outcome == Outcome::Success),
        "the run succeeded: {:?}; {}",
        run.map(|r| r.outcome),
        win.said()
    );
    // The other Protocol read the file it was handed and the parameter it was
    // given, and its output landed where the step said.
    let written = std::fs::read_to_string(&landed).expect("what the other Protocol wrote");
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines, vec!["id,labelled", "1,north:alpha", "2,north:beta"]);
    assert!(
        !root.join("child/build/out.csv").exists(),
        "the other Protocol's own folder is not run in"
    );
}

#[test]
fn a_protocol_from_the_registry_is_given_its_names_in_the_shared_table() {
    let (_held, root) = isolate("registry_reference");
    let proto = root.join("proto");
    parent_protocol(&proto, "registry_reference");
    child_protocol(&root.join("child"));
    let from_registry = run_protocol::FROM_THE_REGISTRY;
    assert_eq!(
        from_registry,
        "A Protocol from the registry cannot be run yet, and this form cannot list its parameters, inputs and outputs. Type a folder's path, such as ../shared."
    );

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_operator("op-run-protocol", &ctx),
        "the form starts on a trusted Protocol: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();

    // With no Protocol chosen the form asks for a folder's path in its own
    // words, and nothing drawn offers the registry. This Protocol's own name
    // holds the word, so the place that names it is left out.
    win.settle();
    assert!(
        win.draws(run_protocol::PROTOCOL_ASKS),
        "{:?}",
        win.last_text
    );
    let offers_the_registry: Vec<&String> = win
        .last_text
        .iter()
        .map(|(_, text)| text)
        .filter(|text| text.to_lowercase().contains("registry"))
        .filter(|text| !text.contains("registry_reference"))
        .collect();
    assert!(offers_the_registry.is_empty(), "{offers_the_registry:?}");

    // A local Protocol the form reads: a row for each thing it declares.
    win.edit(|draft, dir| run_protocol::choose_protocol(draft, dir, "../child"));
    assert!(win.draws("src_csv"), "{:?}", win.last_text);
    assert_eq!(win.count("+ Add entry"), 0, "{:?}", win.last_text);
    assert!(!win.draws(from_registry));

    // A reference arc refuses as written is not called a registry name: the
    // note asks for a path that starts ./ or ../.
    for refused in ["child", "/work/child"] {
        win.edit(|draft, dir| run_protocol::choose_protocol(draft, dir, refused));
        assert!(
            win.draws(run_protocol::NOT_A_FOLDERS_PATH),
            "{refused}: {:?}",
            win.last_text
        );
        assert!(!win.draws(from_registry), "{refused}");
    }
    win.edit(|draft, dir| run_protocol::choose_protocol(draft, dir, "../child"));
    assert!(!win.can_keep(), "the required input is not filled");

    // A reference to the registry: the three fields are the shared form's
    // tables of names and values, and no row of the local Protocol is left.
    win.edit(|draft, dir| run_protocol::choose_protocol(draft, dir, "acme/shared@v1.2.0"));
    assert_eq!(
        win.with_text("protocol").as_deref(),
        Some("acme/shared@v1.2.0")
    );
    assert!(
        win.count("+ Add entry") > 0,
        "the shared form's table of names and values is drawn: {:?}",
        win.last_text
    );
    assert!(!win.draws("src_csv"));
    assert!(win.draws(from_registry), "{:?}", win.last_text);
    assert!(!win.draws(run_protocol::NOT_A_FOLDERS_PATH));
    // Nothing is known of what it declares, so a name typed for it is no
    // fault and the step keeps.
    win.edit(|draft, _| run_protocol::set_entry(draft, "params", "year", "2026"));
    assert!(win.faults_under("params").is_empty());
    assert!(win.can_keep(), "{:?}", win.first_fault());
    win.keep();
    assert!(
        win.app.making_operator().is_none(),
        "the step was kept: {:?}",
        win.app.operation_said()
    );
    let kept = win.app.chart_doc().typed_steps();
    assert_eq!(kept.len(), 1);
    let operator = kept[0].operator.as_ref().expect("an operator step");
    assert_eq!(operator.op_ref, "run_protocol@1");
}

/// `arc run` in `dir`, started as the window starts it: the binary the window
/// runs Protocols with, under the variable that makes it arc. Stopped, and
/// reported as not finished, if it is still going after [`RUN_PATIENCE`].
fn run_as_the_window_does(dir: &Path) -> (bool, String) {
    use std::io::Read as _;
    use std::process::{Command, Stdio};

    let mut child = Command::new(env!("CARGO_BIN_EXE_brightfield-shell"))
        .arg("run")
        .current_dir(dir)
        .env(brightfield_shell::run::RUNNER_ENV, "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the run");
    // Read as it is written, so a long log cannot fill the pipe and hold the
    // run.
    let mut pipe = child.stderr.take().expect("the run's stderr");
    let reader = std::thread::spawn(move || {
        let mut said = String::new();
        let _ = pipe.read_to_string(&mut said);
        said
    });
    let deadline = Instant::now() + RUN_PATIENCE;
    let finished = loop {
        match child.try_wait().expect("ask after the run") {
            Some(status) => break Some(status),
            None if Instant::now() >= deadline => break None,
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    if finished.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let said = reader.join().unwrap_or_default();
    match finished {
        Some(status) => (status.success(), said),
        None => (false, format!("the run did not finish in time\n{said}")),
    }
}

/// The run arc starts for the other Protocol has a cleared environment, and
/// arc runs a line of shell by starting the binary it runs in once more. That
/// process has to be arc as well, or the line is never run.
#[test]
fn a_command_step_in_the_other_protocol_runs_and_its_output_lands() {
    let (_held, root) = isolate("command_in_the_other_protocol");
    let proto = root.join("proto");
    write(
        &proto,
        arc::spec::MANIFEST_FILENAME,
        "\
name: command_in_the_other_protocol
engine: duckdb
steps:
  - name: run_child
    op: run_protocol@1
    with:
      protocol: ../child
      outputs:
        build/out.csv: build/from_child.csv
",
    );
    let child = root.join("child");
    write(
        &child,
        arc::spec::MANIFEST_FILENAME,
        "\
name: copied
outputs:
  - build/out.csv
steps:
  - name: copy_seed
    command: mkdir -p build && cp seed.csv build/out.csv
",
    );
    write(&child, "seed.csv", "id,label\n1,alpha\n");

    let landed = proto.join(LANDED);
    let (succeeded, said) = run_as_the_window_does(&proto);
    assert!(succeeded, "the run succeeded:\n{said}");
    assert_eq!(
        std::fs::read_to_string(&landed).ok().as_deref(),
        Some("id,label\n1,alpha\n"),
        "the file the other Protocol's command wrote landed:\n{said}"
    );
    assert!(
        !child.join("build/out.csv").exists(),
        "the other Protocol's own folder is not run in"
    );
}
