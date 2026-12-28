//! End-to-end window tests for the forms that add a step running a script the
//! Protocol carries: a Python script (`uv@1`), a JavaScript or TypeScript
//! script (`bun@1`) and an R script (`uvr@1`).
//!
//! Each form is found from the palette, shows the script and its digest filled
//! from the Protocol's folder, is kept, saved and run. The suite runs offline
//! and its machine need not hold `uv`, `bun` or `uvr`, so each run finds a
//! stand-in of that name first on `PATH`: a few lines of shell that answer the
//! version question arc asks and write the file the step produces, holding the
//! arguments arc started it with.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use brightfield_protocol::contract::Outcome;
use brightfield_shell::data_grid::use_own_preview_gate_on_this_thread;
use brightfield_shell::design::Mode;
use brightfield_shell::operator_form::OperatorFormMode;
use brightfield_shell::protocol::OFFLINE_VAR;
use brightfield_shell::startup::default_layout;
use brightfield_shell::window::{Boot, MeridianApp};
use brightfield_shell::{protocols_dir, startup, trust};
use sha2::{Digest, Sha256};

use crate::support::agent_protocol;
use crate::support::harness::{collect_text, press, runner};

const DESCRIBE_PATIENCE: Duration = Duration::from_secs(120);
const RUN_PATIENCE: Duration = Duration::from_secs(180);

/// The file every stand-in writes, relative to the Protocol's folder, which is
/// the folder arc starts a script's program in.
const PRODUCED: &str = "out/result.txt";

fn scratch() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        agent_protocol::arc_stores();
        let root =
            std::env::temp_dir().join(format!("bf-script-step-forms-{}", std::process::id()));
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
        self.click(at);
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

    /// Set a `with:` value the shared form draws, as an edit of its field does.
    fn set(&mut self, key: &str, value: serde_json::Value) {
        let making = self.app.making_operator_mut().expect("the form is open");
        making.draft.with.insert(key.to_string(), value);
        making.revalidate();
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

fn sha256_of(contents: &str) -> String {
    format!("{:x}", Sha256::digest(contents.as_bytes()))
}

fn write(dir: &Path, relative: &str, contents: &str) {
    let path = dir.join(relative);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("the folder");
    std::fs::write(path, contents).expect("the file");
}

/// A trusted Protocol folder with one SQL step, a data file a script step can
/// declare it reads, and `files` beside them.
fn protocol_with(dir: &Path, name: &str, files: &[(&str, &str)]) {
    write(
        dir,
        "models/base.sql",
        "CREATE OR REPLACE TABLE base AS SELECT 1 AS id, 'alpha' AS label;\n",
    );
    write(dir, "input.csv", "id,label\n1,alpha\n");
    for (relative, contents) in files {
        write(dir, relative, contents);
    }
    std::fs::write(
        dir.join(arc::spec::MANIFEST_FILENAME),
        format!("name: {name}\nengine: duckdb\nsteps:\n  - name: base\n    sql: models/base.sql\n"),
    )
    .expect("arcform.yaml");
    trust::Store::current()
        .trust(dir)
        .expect("trust the folder");
}

/// Put a stand-in for `program` in a folder of its own under `root` and that
/// folder first on this process's `PATH`, which the run's arc and the programs
/// arc starts inherit. Asked `--version` it answers `version`; started any
/// other way it writes its arguments, one a line, to [`PRODUCED`] under the
/// folder it was started in.
fn stand_in_first_on_path(root: &Path, program: &str, version: &str) {
    let bin = root.join("stand-in-bin");
    std::fs::create_dir_all(&bin).expect("the stand-in's folder");
    let path = bin.join(program);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = \"--version\" ]; then\n\
             \x20 echo \"{program} {version}\"\n\
             \x20 exit 0\n\
             fi\n\
             mkdir -p out\n\
             printf '%s\\n' \"$@\" > {PRODUCED}\n"
        ),
    )
    .expect("the stand-in");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
        .expect("the stand-in is executable");
    let rest = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&rest));
    std::env::set_var("PATH", std::env::join_paths(paths).expect("a PATH"));
}

/// One script form, from the palette to a finished run.
struct Case {
    test: &'static str,
    title: &'static str,
    op_ref: &'static str,
    program: &'static str,
    /// A version of the program no older than the oldest arc runs.
    version: &'static str,
    /// The folder's scripts of this language, in name order: the form opens on
    /// the first and the test then chooses the second from its chip.
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
    /// A script of another language, which the form must not offer.
    other_language: &'static str,
    /// The step name the second script gives.
    step_name: &'static str,
    /// Further `with:` values arc asks for, such as R's version.
    extra: &'static [(&'static str, &'static str)],
    /// Arguments arc starts the program with, each a whole line of what the
    /// stand-in wrote.
    arguments: &'static [&'static str],
    /// What one argument ends with: the script arc hands the program.
    script_argument_ends_with: &'static str,
}

fn found_filled_kept_saved_and_run(case: &Case) {
    let (_held, root) = isolate(case.test);
    let proto = root.join("proto");
    protocol_with(
        &proto,
        case.test,
        &[case.first, case.second, (case.other_language, "x\n")],
    );
    let produced = proto.join(PRODUCED);

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    win.start_from_palette(case.title);

    // The form opens on the first script of its language, with the file's digest.
    {
        let making = win.app.making_operator().expect("the form is open");
        assert_eq!(making.mode, OperatorFormMode::Create);
        assert_eq!(making.draft.op_ref, case.op_ref);
    }
    assert_eq!(win.with_text("script").as_deref(), Some(case.first.0));
    assert_eq!(
        win.with_text("sha256"),
        Some(sha256_of(case.first.1)),
        "the digest is the first script's"
    );
    assert!(
        win.draws(&format!("Matches {}", case.first.0)),
        "the form says the digest matches: {:?}",
        win.last_text
    );
    assert!(
        !win.draws(case.other_language),
        "a script of another language is not offered"
    );

    // Choosing the second script from its chip moves the digest and the name.
    let chip = win
        .text_pos(case.second.0)
        .unwrap_or_else(|| panic!("a chip for {}: {:?}", case.second.0, win.last_text));
    win.click(chip);
    assert_eq!(win.with_text("script").as_deref(), Some(case.second.0));
    assert_eq!(
        win.with_text("sha256"),
        Some(sha256_of(case.second.1)),
        "the digest followed the chosen script"
    );
    assert_eq!(
        win.app
            .making_operator()
            .map(|m| m.draft.step_name.as_str()),
        Some(case.step_name)
    );

    // arc asks for what the step reads and produces before it can be kept.
    assert!(!win.can_keep(), "reads and produces are still blank");
    win.set("reads", serde_json::json!(["input.csv"]));
    win.set("produces", serde_json::json!([PRODUCED]));
    for (key, value) in case.extra {
        assert!(!win.can_keep(), "{key} is still blank");
        win.set(key, serde_json::json!(value));
    }
    assert!(win.can_keep(), "{:?}", win.first_fault());

    win.keep();
    assert!(
        win.app.making_operator().is_none(),
        "the valid form was kept: {:?}",
        win.app.operation_said()
    );
    let kept = win.app.chart_doc().typed_steps();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, case.step_name);
    assert_eq!(
        kept[0].operator.as_ref().map(|o| o.op_ref.as_str()),
        Some(case.op_ref)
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
                .find(|s| s["name"].as_str() == Some(case.step_name))
        })
        .unwrap_or_else(|| panic!("the saved step {}:\n{manifest}", case.step_name));
    assert_eq!(step["op"].as_str(), Some(case.op_ref), "{manifest}");
    let with = &step["with"];
    assert_eq!(with["script"].as_str(), Some(case.second.0), "{manifest}");
    assert_eq!(
        with["sha256"].as_str(),
        Some(sha256_of(case.second.1).as_str()),
        "{manifest}"
    );
    assert_eq!(
        with["reads"],
        serde_yaml::from_str::<serde_yaml::Value>("[input.csv]").expect("yaml"),
        "{manifest}"
    );
    assert_eq!(
        with["produces"],
        serde_yaml::from_str::<serde_yaml::Value>(&format!("[{PRODUCED}]")).expect("yaml"),
        "{manifest}"
    );
    for (key, value) in case.extra {
        assert_eq!(with[*key].as_str(), Some(*value), "{manifest}");
    }

    // Nothing has run the step yet, and only the stand-in writes this file.
    assert!(!produced.exists(), "no run has started the program yet");
    stand_in_first_on_path(&root, case.program, case.version);
    win.run_until_written(&produced);

    let run = win.app.protocol_model().run();
    assert!(
        run.is_some_and(|r| r.outcome == Outcome::Success),
        "the run succeeded: {:?}; {}",
        run.map(|r| r.outcome),
        win.said()
    );
    let written = std::fs::read_to_string(&produced).expect("what the stand-in wrote");
    let lines: Vec<&str> = written.lines().collect();
    for argument in case.arguments {
        assert!(
            lines.contains(argument),
            "arc started {} with {argument}: {lines:?}",
            case.program
        );
    }
    assert!(
        lines
            .iter()
            .any(|line| line.ends_with(case.script_argument_ends_with)),
        "arc handed {} the script: {lines:?}",
        case.program
    );
}

#[test]
fn a_python_script_step_is_found_filled_kept_saved_and_run() {
    found_filled_kept_saved_and_run(&Case {
        test: "python_script_step",
        title: "Run a Python script",
        op_ref: "uv@1",
        program: "uv",
        version: "0.9.9",
        first: ("scripts/clean.py", "print('clean')\n"),
        second: ("scripts/other.py", "print('other')\n"),
        other_language: "scripts/tidy.R",
        step_name: "run_other",
        extra: &[],
        arguments: &["run", "--script"],
        script_argument_ends_with: "/proto/scripts/other.py",
    });
}

#[test]
fn a_javascript_or_typescript_script_step_is_found_filled_kept_saved_and_run() {
    found_filled_kept_saved_and_run(&Case {
        test: "bun_script_step",
        title: "Run a JavaScript or TypeScript script",
        op_ref: "bun@1",
        program: "bun",
        version: "1.3.3",
        first: ("scripts/fetch.mjs", "console.log('fetch')\n"),
        second: ("scripts/shape.ts", "console.log('shape')\n"),
        other_language: "scripts/clean.py",
        step_name: "run_shape",
        extra: &[],
        arguments: &["--no-env-file", "--no-install", "run"],
        // arc runs a copy of the script, under its own name.
        script_argument_ends_with: "/shape.ts",
    });
}

#[test]
fn an_r_script_step_is_found_filled_kept_saved_and_run() {
    found_filled_kept_saved_and_run(&Case {
        test: "r_script_step",
        title: "Run an R script",
        op_ref: "uvr@1",
        program: "uvr",
        version: "0.4.8",
        first: ("scripts/model.R", "cat('model')\n"),
        second: ("scripts/tidy.r", "cat('tidy')\n"),
        other_language: "scripts/clean.py",
        step_name: "run_tidy",
        extra: &[("r", "4.5.1")],
        arguments: &["run", "--unattended", "--"],
        // arc runs a copy of the script with its pins written beneath it.
        script_argument_ends_with: "/script.R",
    });
}

/// Keep is asked with no frame drawn since the script changed on disk, as a key pressed while
/// the form's rail is closed is. The slot's check is asked again first, so the draft is refused
/// with the stale digest's fault and the digest is left for the analyst to take.
#[test]
fn a_script_changed_since_the_form_was_drawn_is_not_kept() {
    let (_held, root) = isolate("changed_before_keep");
    let proto = root.join("proto");
    let script = "scripts/clean.py";
    let before = "print('clean')\n";
    protocol_with(&proto, "changed_before_keep", &[(script, before)]);
    let stale = format!("{script} has changed since this digest was taken");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_operator("op-uv", &ctx),
        "the form starts on a trusted Protocol: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    win.set("reads", serde_json::json!(["input.csv"]));
    win.set("produces", serde_json::json!([PRODUCED]));
    win.settle();
    assert!(win.can_keep(), "{:?}", win.first_fault());

    // The script is edited outside the window, and no frame is drawn before Keep.
    write(&proto, script, "print('clean, and then more')\n");
    assert!(win.can_keep(), "the form has not looked again yet");
    assert!(
        !win.app.keep_operator_draft(&ctx),
        "a stale digest is not kept"
    );
    assert!(win.app.making_operator().is_some(), "the form stays open");
    assert!(win.app.chart_doc().typed_steps().is_empty());
    assert_eq!(win.faults_under("sha256"), vec![stale]);
    assert_eq!(
        win.with_text("sha256"),
        Some(sha256_of(before)),
        "the digest is not changed on its own"
    );
}

/// A kept script step, not yet saved, holds an operator and no SQL. Opened from its row it is
/// given no SQL buffer, SQL typed for it lands nowhere, and Save writes the operator step.
#[test]
fn a_kept_operator_step_opens_as_its_values_with_no_sql_to_edit() {
    let (_held, root) = isolate("kept_operator_opens");
    let proto = root.join("proto");
    let script = "scripts/clean.py";
    protocol_with(
        &proto,
        "kept_operator_opens",
        &[(script, "print('clean')\n")],
    );

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_operator("op-uv", &ctx),
        "the form starts on a trusted Protocol: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    win.set("reads", serde_json::json!(["input.csv"]));
    win.set("produces", serde_json::json!([PRODUCED]));
    win.settle();
    assert!(win.can_keep(), "{:?}", win.first_fault());
    win.keep();
    assert!(
        win.app.making_operator().is_none(),
        "the form was kept: {:?}",
        win.app.operation_said()
    );
    let kept = win.app.chart_doc().typed_steps().to_vec();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let name = kept[0].name.clone();
    assert!(kept[0].holds_no_sql());
    assert!(kept[0].statement.is_empty());

    win.click_step_row(&name);
    let snap = win.app.step_pane_snapshot();
    assert_eq!(snap.step.as_deref(), Some(name.as_str()), "{}", win.said());
    assert!(snap.buffer.is_none(), "no SQL is held: {:?}", snap.buffer);
    assert!(win.app.step_sql_buffer(&name).is_none());

    // The pane draws the step the window holds. arc is not asked to describe
    // a step that is in no file, so two seconds on, time enough for an answer
    // to land, the pane still holds no refusal from arc.
    for _ in 0..8 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        win.settle();
    }
    assert!(
        win.app.step_values_view().is_none(),
        "arc was asked to describe a kept step"
    );
    for line in [
        format!("{name} \u{b7} uv@1"),
        format!("script: {script}"),
        format!("Writes: {PRODUCED}"),
    ] {
        assert!(win.draws(&line), "{line} is not drawn: {:?}", win.last_text);
    }
    assert!(
        !win.last_text
            .iter()
            .any(|(_, text)| text.contains("no step named")),
        "{:?}",
        win.last_text
    );

    // SQL typed for the step, as the editor would type it, has no buffer to land in.
    win.app.set_step_sql_text(&ctx, &name, "SELECT 1 AS n");
    win.settle();
    assert!(win.app.step_sql_buffer(&name).is_none());
    let kept = win.app.chart_doc().typed_steps().to_vec();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        kept[0].operator.as_ref().map(|o| o.op_ref.as_str()),
        Some("uv@1")
    );

    win.cmd_s();
    assert!(
        win.app.chart_doc().typed_steps().is_empty(),
        "Save recorded the step: {}",
        win.said()
    );
    let manifest = std::fs::read_to_string(proto.join(arc::spec::MANIFEST_FILENAME))
        .expect("the Protocol file");
    let saved: serde_yaml::Value =
        serde_yaml::from_str(&manifest).expect("the Protocol file is YAML");
    let step = saved["steps"]
        .as_sequence()
        .and_then(|steps| {
            steps
                .iter()
                .find(|s| s["name"].as_str() == Some(name.as_str()))
        })
        .unwrap_or_else(|| panic!("the saved step {name}:\n{manifest}"));
    assert_eq!(step["op"].as_str(), Some("uv@1"), "{manifest}");
    assert_eq!(step["with"]["script"].as_str(), Some(script), "{manifest}");
    assert!(step.get("sql").is_none(), "{manifest}");
}

#[test]
fn a_script_changed_on_disk_is_a_fault_until_the_files_digest_is_taken() {
    let (_held, root) = isolate("stale_digest");
    let proto = root.join("proto");
    let script = "scripts/clean.py";
    let before = "print('clean')\n";
    let after = "print('clean, and then more')\n";
    protocol_with(&proto, "stale_digest", &[(script, before)]);
    let stale = format!("{script} has changed since this digest was taken");
    let matches = format!("Matches {script}");

    let mut win = Window::empty(&root.join("history"));
    win.open_protocol(&proto);
    let ctx = win.ctx.clone();
    assert!(
        win.app.start_operator("op-uv", &ctx),
        "the form starts on a trusted Protocol: {:?}",
        win.app.operation_said()
    );
    win.wait_for_operator_form();
    win.set("reads", serde_json::json!(["input.csv"]));
    win.set("produces", serde_json::json!([PRODUCED]));
    win.settle();
    assert_eq!(win.with_text("sha256"), Some(sha256_of(before)));
    assert!(win.can_keep(), "{:?}", win.first_fault());
    assert!(win.draws(&matches), "{:?}", win.last_text);
    assert!(!win.draws("Use the file's digest"));

    // The script is edited outside the window, with no edit in the form.
    write(&proto, script, after);
    win.settle();
    assert_eq!(win.faults_under("sha256"), vec![stale.clone()]);
    assert!(!win.can_keep());
    assert!(win.draws(&stale), "{:?}", win.last_text);
    assert!(!win.draws(&matches));
    assert_eq!(
        win.with_text("sha256"),
        Some(sha256_of(before)),
        "the digest is not changed on its own"
    );
    win.keep();
    assert!(
        win.app.making_operator().is_some(),
        "a stale digest is not kept"
    );
    assert!(win.app.chart_doc().typed_steps().is_empty());

    let button = win
        .text_pos("Use the file's digest")
        .unwrap_or_else(|| panic!("the button is drawn: {:?}", win.last_text));
    win.click(button);
    assert_eq!(win.with_text("sha256"), Some(sha256_of(after)));
    assert!(win.faults_under("sha256").is_empty());
    assert!(win.can_keep(), "{:?}", win.first_fault());
    assert!(win.draws(&matches));
    assert!(!win.draws("Use the file's digest"));

    // A script that is no longer in the folder is a fault under its own field.
    std::fs::remove_file(proto.join(script)).expect("remove the script");
    win.settle();
    assert_eq!(
        win.faults_under("script"),
        vec![format!("This Protocol's folder has no file at {script}.")]
    );
    assert!(!win.can_keep());
    win.keep();
    assert!(
        win.app.making_operator().is_some(),
        "a missing script is not kept"
    );
}
