//! The bottom rail is the console: Run log, Problems, Versions, Editor and Tests.
//! Put away, it draws nothing and the canvas reaches the status band; ⌘J
//! opens and closes it, and the palette opens it on a tab.

use crate::support::scenes;

use brightfield_protocol::layout::Flow;
use brightfield_shell::protocol::{self, ProtocolModel, NO_PROBLEMS};
use brightfield_shell::window::Boot;
use brightfield_workbench::arrangement::{CANVAS, LEDGER_RAIL, NAVIGATOR_RAIL, STATUS_BAND};

/// Put the console away, by the Close control on its strip, if it is open.
fn collapse(win: &mut scenes::Window) {
    if !win.app.rail_is_collapsed(LEDGER_RAIL) {
        let control = win
            .app
            .rail_collapse_rect(LEDGER_RAIL)
            .expect("the console drew its collapse control");
        win.click(control.center());
    }
    assert!(
        win.app.rail_is_collapsed(LEDGER_RAIL),
        "the console did not close"
    );
}

/// The words the last frame drew inside `rect`.
fn words_in(win: &scenes::Window, rect: egui::Rect) -> Vec<String> {
    win.drawn
        .iter()
        .filter(|(at, _)| rect.expand(1.0).contains_rect(*at))
        .map(|(_, text)| text.clone())
        .collect()
}

/// A run record of two steps, `load` and `tally`, in which `tally` failed.
fn contract(tally_failed: bool) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../brightfield-protocol/fixtures/sample_run.contract.json");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    if !tally_failed {
        return text.into_bytes();
    }
    let tally = text
        .find("\"name\": \"tally\"")
        .expect("the fixture has a tally step");
    let (head, tail) = text.split_at(tally);
    let tail = tail.replacen("\"state\": \"success\"", "\"state\": \"failed\"", 1);
    format!("{head}{tail}")
        .replacen("\"outcome\": \"success\"", "\"outcome\": \"error\"", 1)
        .into_bytes()
}

/// A window over the run record [`contract`] gives.
fn over_run(tally_failed: bool) -> scenes::Window {
    let inputs = protocol::load_contract_str(&contract(tally_failed)).expect("the record loads");
    scenes::Window::open(Boot::protocol(inputs, Flow::Vertical, None))
}

/// The strip names the console's five tabs in order, each its own pane's
/// title, and no sixth.
#[test]
fn the_console_names_run_log_problems_versions_and_editor() {
    let mut win = scenes::data_file();
    win.open_console();
    for (index, want) in ["Run log", "Problems", "Versions", "Editor", "Tests"]
        .into_iter()
        .enumerate()
    {
        let rect = win
            .app
            .rail_name_rect(LEDGER_RAIL, index)
            .unwrap_or_else(|| panic!("the console drew no name at {index}"));
        let words = words_in(&win, rect);
        assert!(
            words.iter().any(|w| w == want),
            "the console's name at {index} reads {words:?}, not {want:?}"
        );
    }
    assert_eq!(win.app.rail_name_rect(LEDGER_RAIL, 5), None);
}

/// Put away, the console draws nothing: no rect, no strip, no name and no
/// control. The canvas and the navigator take its room and end where the
/// status band begins. Open, its strip ends in a Close control and draws no
/// keycap.
#[test]
fn collapsed_the_console_draws_nothing_and_the_canvas_reaches_the_foot() {
    let mut win = scenes::data_file();
    win.open_console();
    let rect = |win: &scenes::Window, id| {
        win.app
            .region_rect(id)
            .unwrap_or_else(|| panic!("{id:?} drew no rect"))
    };
    let open = rect(&win, LEDGER_RAIL);
    let canvas_open = rect(&win, CANVAS);
    assert!(
        canvas_open.bottom() <= open.top() + 0.5,
        "the canvas {canvas_open:?} runs under the open console {open:?}"
    );
    let close = win
        .app
        .rail_collapse_rect(LEDGER_RAIL)
        .expect("the open console drew the control that closes it");
    assert_eq!(
        words_in(&win, close),
        [brightfield_shell::window::CLOSE_CONSOLE_LABEL],
        "the control that closes the console is not drawn as its word"
    );
    assert!(
        open.right() - close.right() < 24.0,
        "the Close control {close:?} is not at the right end of the console {open:?}"
    );
    assert_eq!(
        win.app.rail_keycap_rect(LEDGER_RAIL),
        None,
        "the console's strip still draws its key"
    );

    collapse(&mut win);
    assert_eq!(
        win.app.region_rect(LEDGER_RAIL),
        None,
        "the console put away still has a rect"
    );
    assert_eq!(win.app.rail_collapse_rect(LEDGER_RAIL), None);
    assert_eq!(win.app.rail_summary_rect(LEDGER_RAIL), None);
    for index in 0..4 {
        assert_eq!(
            win.app.rail_name_rect(LEDGER_RAIL, index),
            None,
            "the console put away drew its name at {index}"
        );
    }
    let foot = rect(&win, STATUS_BAND);
    for id in [CANVAS, NAVIGATOR_RAIL] {
        let drawn = rect(&win, id);
        assert!(
            (foot.top() - drawn.bottom()).abs() < 0.5,
            "{id:?} ends at {} and the status band begins at {}",
            drawn.bottom(),
            foot.top()
        );
    }
    let canvas = rect(&win, CANVAS);
    assert!(
        (canvas.height() - canvas_open.height() - open.height()).abs() < 0.5,
        "the canvas grew from {} to {}, which is not the console's {}",
        canvas_open.height(),
        canvas.height(),
        open.height()
    );
}

/// ⌘J opens the console and closes it again, and is answered as the
/// console's key.
#[test]
fn cmd_j_opens_and_closes_the_console() {
    let mut win = scenes::data_file();
    collapse(&mut win);
    win.press("cmd-j");
    assert_eq!(win.answered, ["toggle-console"]);
    assert!(!win.app.rail_is_collapsed(LEDGER_RAIL), "⌘J left it closed");
    win.press("cmd-j");
    assert_eq!(win.answered, ["toggle-console"]);
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL), "⌘J left it open");
}

/// The key a failed run's banner names for the Run log is `open-run-log`'s
/// (`a_run_refused_before_its_step_loop_leaves_no_progress_standing` reads the
/// banner for it). Pressed while the console is open on another tab, it leaves
/// the console open and on the Run log, where the console's own key would put
/// the console away.
#[test]
fn the_key_a_failed_run_names_opens_the_run_log_over_another_tab() {
    let key_of = |longname: &str| {
        brightfield_keys::registry()
            .iter()
            .find(|v| v.longname == longname)
            .and_then(brightfield_keys::VerbEntry::primary_key)
            .unwrap_or_else(|| panic!("the registry binds a key to {longname}"))
    };
    let mut win = over_run(true);
    win.choose("open-run-quality");
    assert!(!win.app.rail_is_collapsed(LEDGER_RAIL));
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Problems")
    );
    win.press(key_of("open-run-log"));
    assert_eq!(win.answered, ["open-run-log"]);
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "the Run log's key put the console away"
    );
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Run log")
    );
    // From a closed console that last showed another tab, it opens on the Run log too.
    win.choose("open-run-quality");
    collapse(&mut win);
    win.press(key_of("open-run-log"));
    assert!(!win.app.rail_is_collapsed(LEDGER_RAIL));
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Run log")
    );
    // The console's own key is the one that would not have done: it closes the open console.
    win.press(key_of("toggle-console"));
    assert!(win.app.rail_is_collapsed(LEDGER_RAIL));
}

/// Problems lists each step the last run failed, with what the record says
/// of it, and leaves out the steps that succeeded.
#[test]
fn problems_lists_the_failed_steps_of_the_last_run_with_their_messages() {
    let mut win = over_run(true);
    let problems = win.app.protocol_model().problems();
    assert_eq!(
        problems,
        [protocol::Problem {
            step: "tally".to_owned(),
            message: "not materialised: step tally failed".to_owned(),
            check: None,
        }]
    );
    win.choose("open-run-quality");
    assert_eq!(win.applied, ["open-run-quality"]);
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Problems")
    );
    let rail = win.app.region_rect(LEDGER_RAIL).expect("the console drew");
    let words = words_in(&win, rail);
    for want in ["tally", "not materialised: step tally failed"] {
        assert!(
            words.iter().any(|w| w == want),
            "Problems drew {words:?}, without {want:?}"
        );
    }
    assert!(!words.iter().any(|w| w == NO_PROBLEMS));
}

/// Over a run with no failed step, Problems says so.
#[test]
fn problems_says_so_when_the_last_run_had_none() {
    let mut win = over_run(false);
    assert!(win.app.protocol_model().problems().is_empty());
    win.choose("open-run-quality");
    let rail = win.app.region_rect(LEDGER_RAIL).expect("the console drew");
    let words = words_in(&win, rail);
    assert!(
        words.iter().any(|w| w == NO_PROBLEMS),
        "Problems drew {words:?}"
    );
}

/// Chosen from the palette, a tab's verb opens the collapsed console on that
/// tab.
#[test]
fn the_palette_opens_the_console_on_a_tab() {
    let mut win = scenes::data_file();
    assert!(win.graph_to_canvas(), "the graph took no canvas");
    collapse(&mut win);
    win.press("cmd-shift-p");
    assert_eq!(win.app.open_overlay(), Some("palette"));
    win.type_text("open-run-quality");
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.open_overlay(), None, "the palette stayed open");
    assert!(
        !win.app.rail_is_collapsed(LEDGER_RAIL),
        "the console stayed shut"
    );
    assert_eq!(
        win.app.rail_pane_title(LEDGER_RAIL).as_deref(),
        Some("Problems")
    );
}

/// A run that ended before `arc` wrote a record leaves its log as the latest
/// entry, even over an earlier run's record; a run that wrote one leaves the
/// run's state.
#[test]
fn the_latest_entry_is_the_logs_last_line_only_for_a_run_that_wrote_no_record() {
    let manifest = "name: one\nengine: duckdb\nsteps:\n  - name: read\n    op: http_fetch@1\n    \
                    with:\n      url: https://example.invalid/a.csv\n      out: build/a.csv\n";
    let mut model = ProtocolModel::new(
        protocol::load_protocol_str(manifest, &[]).expect("the manifest loads"),
        Flow::Vertical,
    );
    model.set_run_log("starting\narc: the manifest was refused\n\n".to_owned());
    assert_eq!(
        model.latest_log_entry().as_deref(),
        Some("arc: the manifest was refused")
    );

    let mut recorded = ProtocolModel::new(
        protocol::load_contract_str(&contract(true)).expect("the record loads"),
        Flow::Vertical,
    );
    recorded.set_run_log("step 'tally' failed\n".to_owned());
    assert_eq!(
        recorded.latest_log_entry().as_deref(),
        Some("last run \u{b7} failed")
    );

    // A later run that wrote no record, over the same folder: the record held
    // is the earlier run's, so the log's line is the latest entry, and
    // Problems reads nothing off the earlier record.
    recorded.set_unrecorded_run_log("arc: the manifest was refused\n".to_owned());
    assert_eq!(
        recorded.latest_log_entry().as_deref(),
        Some("arc: the manifest was refused")
    );
    assert!(recorded.problems().is_empty());
    assert!(recorded.last_run_unrecorded());
    assert_eq!(recorded.run_heading(), protocol::NO_RECORD_HEADING);
}

/// The run panes head with the record's run id and outcome while it is the
/// last run's, and not after a later run wrote no record.
#[test]
fn the_run_panes_head_with_the_last_runs_record_and_not_an_older_one() {
    let mut model = ProtocolModel::new(
        protocol::load_contract_str(&contract(false)).expect("the record loads"),
        Flow::Vertical,
    );
    let id = model.run().expect("a run").run_id.clone();
    assert_eq!(model.run_heading(), format!("{id} \u{b7} success"));
    model.set_unrecorded_run_log("arc: the manifest was refused\n".to_owned());
    assert!(
        !model.run_heading().contains(&id),
        "{}",
        model.run_heading()
    );
}

/// Over a Protocol never run, a run that wrote no record is the last run, and
/// it has no problems to list: Problems says it wrote no record.
#[test]
fn problems_says_a_refused_first_run_wrote_no_record() {
    let manifest = "name: one\nengine: duckdb\nsteps:\n  - name: read\n    op: http_fetch@1\n    \
                    with:\n      url: https://example.invalid/a.csv\n      out: build/a.csv\n";
    let mut model = ProtocolModel::new(
        protocol::load_protocol_str(manifest, &[]).expect("the manifest loads"),
        Flow::Vertical,
    );
    assert!(model.run().is_none());
    model.set_unrecorded_run_log("arc: refused\n".to_owned());
    assert!(model.last_run_unrecorded());
    assert!(model.problems().is_empty());
}

/// A record that lands after a run that wrote none is the last run's again:
/// the heading, the latest entry and Problems read it.
#[test]
fn a_record_landing_after_a_refused_run_is_read_again() {
    let mut model = ProtocolModel::new(
        protocol::load_contract_str(&contract(false)).expect("the record loads"),
        Flow::Vertical,
    );
    model.set_unrecorded_run_log("arc: the manifest was refused\n".to_owned());
    assert!(model.last_run_unrecorded());

    let dir = scenes::scratch().join("console-newer-record");
    let runs = brightfield_shell::run::runs_dir(&dir);
    std::fs::create_dir_all(&runs).expect("a runs folder");
    let newer = String::from_utf8(contract(true))
        .expect("utf-8")
        .replace("20260718-100107-208baa40", "20260719-090000-00000001");
    std::fs::write(runs.join("20260719-090000-00000001.json"), newer).expect("the record");
    assert!(
        model.adopt_newest_run(&dir),
        "the newer record was not taken on"
    );

    assert!(!model.last_run_unrecorded());
    assert_ne!(model.run_heading(), protocol::NO_RECORD_HEADING);
    assert_eq!(
        model.latest_log_entry().as_deref(),
        Some("last run \u{b7} failed")
    );
    assert_eq!(model.problems().len(), 1);
}

/// The same record taken on again after a run that wrote none is still the
/// older run's: the refusal stays the latest entry.
#[test]
fn the_same_record_taken_on_again_leaves_the_refused_run_the_last() {
    let mut model = ProtocolModel::new(
        protocol::load_contract_str(&contract(false)).expect("the record loads"),
        Flow::Vertical,
    );
    model.set_unrecorded_run_log("arc: the manifest was refused\n".to_owned());

    let dir = scenes::scratch().join("console-same-record");
    let runs = brightfield_shell::run::runs_dir(&dir);
    std::fs::create_dir_all(&runs).expect("a runs folder");
    std::fs::write(runs.join("20260718-100107-208baa40.json"), contract(false))
        .expect("the record");
    assert!(model.adopt_newest_run(&dir), "the record was not taken on");

    assert!(model.last_run_unrecorded());
    assert_eq!(
        model.latest_log_entry().as_deref(),
        Some("arc: the manifest was refused")
    );
}

/// `format_step_line` turns terminal stream entries into `{step} · {word}` with
/// `{duration}` when the stream carried one, using `status_word`'s words, and
/// returns `None` while a step is still running.
#[test]
fn format_step_line_uses_status_words_and_durations() {
    use brightfield_protocol::fold_stream;

    let state = fold_stream(
        "{\"step\":\"fetch\",\"state\":\"running\",\"ts\":\"2026-07-18T10:01:07.000Z\"}\n\
         {\"step\":\"fetch\",\"state\":\"success\",\"ts\":\"2026-07-18T10:01:08.200Z\"}\n\
         {\"step\":\"tally\",\"state\":\"failed\",\"duration_sec\":0.4}\n\
         {\"step\":\"check\",\"state\":\"error\",\"duration_sec\":1.0}\n\
         {\"step\":\"export\",\"state\":\"skipped\",\"ts\":\"2026-07-18T10:01:09Z\"}\n\
         {\"step\":\"bare\",\"state\":\"success\",\"ts\":\"2026-07-18T10:01:09Z\"}\n\
         {\"step\":\"still\",\"state\":\"running\",\"ts\":\"2026-07-18T10:01:10Z\"}\n",
    );
    assert_eq!(
        protocol::format_step_line("fetch", &state.steps["fetch"]).as_deref(),
        Some("fetch \u{b7} ok \u{b7} 1.2s")
    );
    assert_eq!(
        protocol::format_step_line("tally", &state.steps["tally"]).as_deref(),
        Some("tally \u{b7} failed \u{b7} 0.4s")
    );
    assert_eq!(
        protocol::format_step_line("check", &state.steps["check"]).as_deref(),
        Some("check \u{b7} failed \u{b7} 1.0s")
    );
    assert_eq!(
        protocol::format_step_line("export", &state.steps["export"]).as_deref(),
        Some("export \u{b7} skipped")
    );
    assert_eq!(
        protocol::format_step_line("bare", &state.steps["bare"]).as_deref(),
        Some("bare \u{b7} ok")
    );
    assert_eq!(
        protocol::format_step_line("still", &state.steps["still"]),
        None
    );
}

/// Pushing step lines updates the model's live latest entry, and setting the
/// captured run log keeps the step lines ahead of it.
#[test]
fn push_step_line_updates_latest_entry_and_survives_captured_log() {
    let manifest = "name: one\nengine: duckdb\nsteps:\n  - name: read\n    op: http_fetch@1\n    \
                    with:\n      url: https://example.invalid/a.csv\n      out: build/a.csv\n";
    let mut model = ProtocolModel::new(
        protocol::load_protocol_str(manifest, &[]).expect("the manifest loads"),
        Flow::Vertical,
    );
    model.push_step_line("fetch \u{b7} ok \u{b7} 1.2s".to_owned());
    assert_eq!(
        model.latest_log_entry().as_deref(),
        Some("fetch \u{b7} ok \u{b7} 1.2s")
    );
    model.push_step_line("tally \u{b7} ok \u{b7} 0.4s".to_owned());
    assert_eq!(
        model.latest_log_entry().as_deref(),
        Some("tally \u{b7} ok \u{b7} 0.4s")
    );
    assert_eq!(
        model.step_lines(),
        ["fetch \u{b7} ok \u{b7} 1.2s", "tally \u{b7} ok \u{b7} 0.4s"]
    );
    model.set_run_log("captured line\n".to_owned());
    assert_eq!(
        model.step_lines(),
        ["fetch \u{b7} ok \u{b7} 1.2s", "tally \u{b7} ok \u{b7} 0.4s"]
    );
    assert_eq!(model.run_log(), Some("captured line\n"));
}

/// A stand-in runner script that waits on `release` before exiting, optionally
/// writing a run contract and printing `stdout_line`.
#[cfg(unix)]
fn stand_in_runner(
    dir: &std::path::Path,
    release: &std::path::Path,
    stdout_line: &str,
    record_json: Option<(&std::path::Path, &str)>,
) -> brightfield_shell::run::Runner {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join("stand-in-arc");
    let write_record = match record_json {
        Some((path, payload)) => {
            let source = dir.join("record-payload.json");
            std::fs::write(&source, payload).expect("the record payload writes");
            format!(
                "mkdir -p '{}' && cp '{}' '{}.tmp' && mv '{}.tmp' '{}'\n",
                path.parent().expect("runs dir").display(),
                source.display(),
                path.display(),
                path.display(),
                path.display(),
            )
        }
        None => String::new(),
    };
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" != \"run\" ]; then exec '{real}' \"$@\"; fi\n\
             n=0; while [ ! -e '{release}' ] && [ \"$n\" -lt 3000 ]; do sleep 0.01; n=$((n+1)); done\n\
             {write_record}\
             printf '%s\\n' '{stdout_line}'\n",
            real = env!("CARGO_BIN_EXE_brightfield-shell"),
            release = release.display(),
        ),
    )
    .expect("the stand-in script writes");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("the stand-in script is executable");
    brightfield_shell::run::Runner::at(script)
}

/// Drive frames until `ready` holds, failing if the deadline passes.
#[cfg(unix)]
fn frames_until(win: &mut scenes::Window, what: &str, ready: impl Fn(&scenes::Window) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !ready(win) {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} did not happen inside 30s"
        );
        win.frame(egui::Modifiers::NONE, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The Run log body region inside the console, excluding its top strip so
/// assertions read pane lines rather than the strip's latest-entry summary.
#[cfg(unix)]
fn console_body(win: &scenes::Window) -> egui::Rect {
    let rail = win.app.region_rect(LEDGER_RAIL).expect("the console drew");
    let strip_bottom = win
        .app
        .rail_summary_rect(LEDGER_RAIL)
        .map_or(rail.top(), |summary| summary.bottom());
    egui::Rect::from_min_max(egui::pos2(rail.left(), strip_bottom), rail.max)
}

/// The position of the first drawn text inside `rect` matching `want`.
#[cfg(unix)]
fn rect_for_text(win: &scenes::Window, rect: egui::Rect, want: &str) -> Option<egui::Rect> {
    win.drawn
        .iter()
        .find(|(at, text)| rect.expand(1.0).contains_rect(*at) && text.contains(want))
        .map(|(at, _)| *at)
}

/// During a run, the console takes each step's line from the live stream as
/// that step finishes, both in the open Run log pane and as the latest entry at
/// its strip's trailing end, without duplicating lines across polls.
#[cfg(unix)]
#[test]
fn during_a_run_the_console_takes_each_steps_line_as_it_finishes() {
    use std::io::Write;

    let dir = scenes::scratch().join("console-live-steps");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let csv = dir.join("sales.csv");
    std::fs::write(&csv, "item,amount\na,1\nb,2\n").expect("a CSV writes");
    let release = dir.join("release");
    let runner = stand_in_runner(&dir, &release, "done", None);
    let boot = Boot::data_file(&csv.to_string_lossy()).expect("the CSV opens");
    let mut win = scenes::Window::open_with_runner(boot, Some(runner));

    win.choose("open-run-log");
    assert!(
        win.app.run_protocol(&win.ctx.clone()),
        "the run did not start"
    );
    win.settle();
    assert!(win.app.run_in_progress(), "the run finished early");

    let runs = brightfield_shell::run::runs_dir(&dir);
    std::fs::create_dir_all(&runs).expect("the runs folder");
    let stream = runs.join("live.jsonl");

    // A `running` line emits no console line yet.
    std::fs::write(
        &stream,
        "{\"step\":\"fetch\",\"state\":\"running\",\"ts\":\"2026-07-18T10:01:07.000Z\"}\n",
    )
    .expect("the running line writes");
    win.settle();
    assert!(
        win.app.protocol_model().step_lines().is_empty(),
        "a running step pushed a line early: {:?}",
        win.app.protocol_model().step_lines()
    );

    // First step finishes: its line arrives in Run log and on the strip.
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&stream)
            .expect("the stream opens");
        writeln!(
            f,
            "{{\"step\":\"fetch\",\"state\":\"success\",\"ts\":\"2026-07-18T10:01:08.200Z\"}}"
        )
        .expect("step 1 writes");
    }
    frames_until(&mut win, "the first step line arriving", |w| {
        w.app.protocol_model().step_lines().len() == 1
    });
    win.settle();
    let first = "fetch \u{b7} ok \u{b7} 1.2s";
    assert_eq!(win.app.protocol_model().step_lines(), [first]);
    assert_eq!(win.app.latest_log_entry().as_deref(), Some(first));
    let body = console_body(&win);
    let first_rect = rect_for_text(&win, body, first).expect("Run log drew the first step's line");

    // Second step finishes: appended under the first, and becomes the latest entry.
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&stream)
            .expect("the stream opens");
        writeln!(
            f,
            "{{\"step\":\"tally\",\"state\":\"failed\",\"duration_sec\":0.4}}"
        )
        .expect("step 2 writes");
    }
    frames_until(&mut win, "the second step line arriving", |w| {
        w.app.protocol_model().step_lines().len() == 2
    });
    win.settle();
    let second = "tally \u{b7} failed \u{b7} 0.4s";
    assert_eq!(win.app.protocol_model().step_lines(), [first, second]);
    assert_eq!(win.app.latest_log_entry().as_deref(), Some(second));
    let body = console_body(&win);
    let second_rect =
        rect_for_text(&win, body, second).expect("Run log drew the second step's line");
    assert!(
        first_rect.bottom() <= second_rect.top(),
        "the second step's line is not below the first"
    );

    // Third step finishes in today's `arc` shape (`{step, state, ts}` alone,
    // no `running` line and no `duration_sec`): rendered without a duration.
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&stream)
            .expect("the stream opens");
        writeln!(
            f,
            "{{\"step\":\"load\",\"state\":\"success\",\"ts\":\"2026-07-18T10:01:09Z\"}}"
        )
        .expect("step 3 writes");
    }
    frames_until(&mut win, "the third step line arriving", |w| {
        w.app.protocol_model().step_lines().len() == 3
    });
    win.settle();
    let third = "load \u{b7} ok";
    assert_eq!(
        win.app.protocol_model().step_lines(),
        [first, second, third]
    );
    assert_eq!(win.app.latest_log_entry().as_deref(), Some(third));

    // Extra frames with nothing appended do not duplicate any line.
    win.settle();
    assert_eq!(
        win.app.protocol_model().step_lines(),
        [first, second, third]
    );

    // The open console's strip shows the newest step's line at its trailing end.
    let summary = win
        .app
        .rail_summary_rect(LEDGER_RAIL)
        .expect("the open console's strip drew its latest entry");
    assert!(
        words_in(&win, summary).iter().any(|w| w == third),
        "the strip reads {:?}, not {third:?}",
        words_in(&win, summary)
    );

    // Put away, the console draws nothing, and the status band says a run is
    // under way.
    collapse(&mut win);
    assert_eq!(win.app.region_rect(LEDGER_RAIL), None);
    let run_status = win
        .app
        .rail()
        .rects
        .iter()
        .find(|(id, _)| *id == brightfield_shell::window::RUN_STATUS_ID)
        .map(|(_, rect)| *rect)
        .expect("the status band drew its run status");
    assert_eq!(
        words_in(&win, run_status),
        [brightfield_shell::window::RUN_STATUS_RUNNING],
        "the status band does not say the run is under way"
    );

    std::fs::write(&release, b"").expect("release writes");
    frames_until(&mut win, "the stand-in run landing", |w| {
        !w.app.run_in_progress()
    });
}

/// A real run through the pinned `arc` runner produces `{step} · ok` from its
/// live `.jsonl` stream (with no duration, since `arc` writes `{step, state, ts}`
/// on completion alone) and places the captured output below it.
#[test]
fn a_real_run_records_its_step_line_ahead_of_the_captured_log() {
    let dir = scenes::scratch().join("console-real-run");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let csv = dir.join("tiny.csv");
    std::fs::write(&csv, "item,amount\na,1\nb,2\n").expect("a CSV writes");
    let boot = Boot::data_file(&csv.to_string_lossy()).expect("the CSV opens");
    let mut win = scenes::Window::open(boot);

    win.choose("open-run-log");
    assert!(
        win.app.run_protocol(&win.ctx.clone()),
        "the real run did not start"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while win.app.run_in_progress() {
        assert!(
            std::time::Instant::now() < deadline,
            "the real run did not finish inside 120s"
        );
        win.frame(egui::Modifiers::NONE, Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    win.settle();

    let step_line = "load \u{b7} ok";
    assert_eq!(win.app.protocol_model().step_lines(), [step_line]);
    let captured = win
        .app
        .protocol_model()
        .run_log()
        .expect("the real run left captured output");
    let first_captured = captured
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .expect("the captured log has a non-empty line");
    assert_eq!(
        win.app.latest_log_entry().as_deref(),
        Some("last run \u{b7} success")
    );
    let rail = win.app.region_rect(LEDGER_RAIL).expect("the console drew");
    let strip_bottom = win
        .app
        .rail_summary_rect(LEDGER_RAIL)
        .map_or(rail.top(), |summary| summary.bottom());
    let body = egui::Rect::from_min_max(egui::pos2(rail.left(), strip_bottom), rail.max);
    let step_rect = win
        .drawn
        .iter()
        .find(|(at, text)| body.expand(1.0).contains_rect(*at) && text == step_line)
        .map(|(at, _)| *at)
        .expect("Run log drew the real run's step line");
    let log_rect = win
        .drawn
        .iter()
        .find(|(at, text)| {
            at.top() >= body.top() - 1.0
                && at.top() < body.bottom()
                && at.left() >= body.left() - 1.0
                && text.contains(first_captured)
        })
        .map(|(at, _)| *at)
        .expect("Run log drew the real run's captured output");
    assert!(
        step_rect.bottom() <= log_rect.top(),
        "the real run's captured log did not follow its step line"
    );
}

/// When the run finishes and reloads its record, the step lines recorded from
/// the stream stay at the top of Run log and the captured stdout/stderr log
/// follows them.
#[cfg(unix)]
#[test]
fn when_the_run_ends_the_captured_log_follows_the_step_lines() {
    let dir = scenes::scratch().join("console-captured-follows");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let csv = dir.join("sales.csv");
    std::fs::write(&csv, "item,amount\na,1\nb,2\n").expect("a CSV writes");
    let runs = brightfield_shell::run::runs_dir(&dir);
    std::fs::create_dir_all(&runs).expect("the runs folder");
    let record_path = runs.join("20260718-100107-208baa40.json");
    let record_body = r#"{
  "contract_version": "b4/1",
  "run": {
    "run_id": "20260718-100107-208baa40",
    "attempt_id": "20260718-100107-208baa40",
    "protocol": { "name": "sales" },
    "engine": { "arc": "0.1.0", "duckdb": "v2.0.0" },
    "params": [],
    "started_at": "2026-07-18T10:01:07Z",
    "finished_at": "2026-07-18T10:01:09Z",
    "outcome": "success"
  },
  "assets": [
    {
      "id": "table:sales", "kind": "table", "name": "sales",
      "path": null, "bytes": null, "row_count": 2, "content_hash": null,
      "produced_by": "load", "consumed_by": []
    }
  ],
  "steps": [
    {
      "name": "load", "kind": "sql",
      "sql": {
        "model_path": "models/load.sql", "sql_hash": "h1",
        "statements": [{ "produces": ["sales"], "reads": [] }]
      },
      "status": { "state": "success" },
      "start_sec": 0.0, "duration_sec": 1.5
    }
  ]
}"#;
    let release = dir.join("release");
    let captured = "arc captured output after steps";
    let runner = stand_in_runner(&dir, &release, captured, Some((&record_path, record_body)));
    let boot = Boot::data_file(&csv.to_string_lossy()).expect("the CSV opens");
    let mut win = scenes::Window::open_with_runner(boot, Some(runner));

    win.choose("open-run-log");
    assert!(
        win.app.run_protocol(&win.ctx.clone()),
        "the run did not start"
    );
    win.settle();

    let stream = runs.join("live.jsonl");
    std::fs::write(
        &stream,
        "{\"step\":\"load\",\"state\":\"running\",\"ts\":\"2026-07-18T10:01:07.000Z\"}\n\
         {\"step\":\"load\",\"state\":\"success\",\"ts\":\"2026-07-18T10:01:08.500Z\"}\n\
         {\"step\":\"tally\",\"state\":\"skipped\",\"ts\":\"2026-07-18T10:01:09.000Z\"}\n",
    )
    .expect("the stream writes");
    frames_until(&mut win, "both step lines arriving", |w| {
        w.app.protocol_model().step_lines().len() == 2
    });

    std::fs::write(&release, b"").expect("release writes");
    frames_until(&mut win, "the run landing", |w| !w.app.run_in_progress());
    win.settle();

    let first = "load \u{b7} ok \u{b7} 1.5s";
    let second = "tally \u{b7} skipped";
    assert_eq!(win.app.protocol_model().step_lines(), [first, second]);
    assert!(
        win.app
            .protocol_model()
            .run_log()
            .is_some_and(|log| log.contains(captured)),
        "the captured log was not kept: {:?}",
        win.app.protocol_model().run_log()
    );
    assert_eq!(
        win.app.latest_log_entry().as_deref(),
        Some("last run \u{b7} success")
    );

    let body = console_body(&win);
    let first_rect = rect_for_text(&win, body, first).expect("Run log kept the first step's line");
    let second_rect =
        rect_for_text(&win, body, second).expect("Run log kept the second step's line");
    let log_rect = rect_for_text(&win, body, captured).expect("Run log drew the captured log");
    assert!(
        first_rect.bottom() <= second_rect.top(),
        "step lines are out of order"
    );
    assert!(
        second_rect.bottom() <= log_rect.top(),
        "the captured log did not follow the step lines"
    );
}
