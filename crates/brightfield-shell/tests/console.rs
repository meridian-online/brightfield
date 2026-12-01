//! The bottom rail is the console: Run log, Problems, Versions and Editor.
//! Collapsed, it is one line holding the latest entry and the key that opens
//! it; ⌘J opens and closes it, and the palette opens it on a tab.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_keys::{keys_label, KeyPlatform};
use brightfield_protocol::layout::Flow;
use brightfield_shell::protocol::{self, ProtocolModel, NO_PROBLEMS};
use brightfield_shell::window::Boot;
use brightfield_workbench::arrangement::LEDGER_RAIL;

/// Put the console away to its one line, by its collapse control, if it is
/// open.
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

/// The strip names the console's four tabs in order, each its own pane's
/// title, and no fifth.
#[test]
fn the_console_names_run_log_problems_versions_and_editor() {
    let win = scenes::data_file();
    for (index, want) in ["Run log", "Problems", "Versions", "Editor"]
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
    assert_eq!(win.app.rail_name_rect(LEDGER_RAIL, 4), None);
}

/// Collapsed, the console is its one line: the latest entry, then the key
/// that opens it, then the control it stands for.
///
/// Watched failing: with the window handing the strip no keycap, the expect on
/// `rail_keycap_rect` fails.
#[test]
fn collapsed_the_console_is_one_line_with_the_latest_entry_and_its_key() {
    let mut win = scenes::data_file();
    collapse(&mut win);
    let summary = win
        .app
        .rail_summary_rect(LEDGER_RAIL)
        .expect("the collapsed console drew its latest entry");
    let keycap = win
        .app
        .rail_keycap_rect(LEDGER_RAIL)
        .expect("the collapsed console drew its key");
    let control = win
        .app
        .rail_collapse_rect(LEDGER_RAIL)
        .expect("the collapsed console drew its control");
    let entry = win
        .app
        .latest_log_entry()
        .expect("a Protocol with a step has a latest entry");
    assert!(entry.starts_with("last "), "the entry reads {entry:?}");
    assert!(
        words_in(&win, summary).contains(&entry),
        "the line reads {:?}, not {entry:?}",
        words_in(&win, summary)
    );
    let key = keys_label("cmd-j", KeyPlatform::host());
    assert!(
        words_in(&win, keycap).contains(&key),
        "the keycap reads {:?}, not {key:?}",
        words_in(&win, keycap)
    );
    assert!(summary.right() <= keycap.left() && keycap.right() <= control.left());
    let rail = win.app.region_rect(LEDGER_RAIL).expect("the console drew");
    assert!(
        summary.center().y >= rail.top()
            && summary.center().y <= rail.top() + keycap.height() * 2.0,
        "the line is not the console's head"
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
