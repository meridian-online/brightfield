//! A chart spec opened on its own has no Protocol behind it, so the rails that
//! would list a Protocol's tables and runs say what the open chart is instead.

use crate::support::{
    harness::{compose, example, housing},
    scenes,
};

use brightfield_protocol::layout::Flow;
use brightfield_shell::window::Boot;
use brightfield_workbench::arrangement::LEDGER_RAIL;

/// The console's tabs, by their place on the strip.
const RUN_LOG: usize = 0;
const PROBLEMS: usize = 1;

/// What the rails say to a Protocol's author over a Protocol with nothing in
/// it, none of which is true of a chart.
const PROTOCOL_WORDS: [&str; 5] = [
    "No assets yet",
    "This protocol declares no assets",
    "manifest",
    "Not run",
    "once the Protocol runs",
];

/// The window `brightfield <example>` opens.
fn opened(name: &str) -> scenes::Window {
    let path = example(name);
    let boot = Boot::open(&path.to_string_lossy(), Flow::Vertical, None)
        .unwrap_or_else(|e| panic!("{name} opens: {e}"));
    scenes::Window::open(boot)
}

/// Put the console on the tab at `index`, opening it first if it is closed.
fn console_tab(win: &mut scenes::Window, index: usize) {
    if win.app.rail_is_collapsed(LEDGER_RAIL) {
        win.press("cmd-j");
    }
    let name = win
        .app
        .rail_name_rect(LEDGER_RAIL, index)
        .unwrap_or_else(|| panic!("the console drew no tab at {index}"));
    win.click(name.center());
}

#[track_caller]
fn says(win: &scenes::Window, want: &str) {
    assert!(
        win.drawn.iter().any(|(_, text)| text == want),
        "nothing on screen reads {want:?}: {:#?}",
        win.drawn
    );
}

#[track_caller]
fn says_nothing_of_a_protocol(win: &scenes::Window) {
    for words in PROTOCOL_WORDS {
        assert!(
            !win.drawn.iter().any(|(_, text)| text.contains(words)),
            "the window tells a chart's reader {words:?}: {:#?}",
            win.drawn
        );
    }
}

#[test]
fn the_rails_over_a_chart_spec_describe_that_spec() {
    let mut win = opened("bars.yaml");
    console_tab(&mut win, RUN_LOG);
    says(&win, "No Protocol is open");
    says(
        &win,
        "bars.yaml is a chart opened on its own and reads fruit. Open a data file or a \
         Protocol to list its tables and steps here.",
    );
    says(&win, "Nothing to run");
    says(
        &win,
        "bars.yaml is a chart opened on its own, with no steps to run. Open a data file or a \
         Protocol, and the log of its last run appears here.",
    );
    says_nothing_of_a_protocol(&win);

    console_tab(&mut win, PROBLEMS);
    says(
        &win,
        "bars.yaml is a chart opened on its own, with no steps to run. Open a data file or a \
         Protocol, and each step its last run failed appears here, with why.",
    );
    says_nothing_of_a_protocol(&win);
}

/// A spec of several plots is a dashboard, and each data source is named.
#[test]
fn a_spec_of_two_plots_is_called_a_dashboard_and_names_both_sources() {
    let win = opened("dashboard.yaml");
    says(
        &win,
        "dashboard.yaml is a dashboard opened on its own and reads points and fruit. Open a \
         data file or a Protocol to list its tables and steps here.",
    );
}

/// The words follow the document: a data file opened over the chart opens as a
/// Protocol, whose rails list its table and its run.
#[test]
fn opening_a_data_file_over_a_chart_takes_the_charts_words_away() {
    let mut win = opened("bars.yaml");
    console_tab(&mut win, RUN_LOG);
    says(&win, "No Protocol is open");
    says(&win, "Nothing to run");

    let csv = scenes::scratch().join("over_a_chart.csv");
    std::fs::copy(housing(), &csv).expect("the sample copies");
    win.open_path(&csv);
    assert!(
        win.app.protocol_doc().model.has_assets(),
        "the data file's table is open: {}",
        win.said()
    );
    for words in ["No Protocol is open", "Nothing to run", "bars.yaml"] {
        assert!(
            !win.drawn.iter().any(|(_, text)| text.contains(words)),
            "the rails still read {words:?} over a Protocol: {:#?}",
            win.drawn
        );
    }
}

/// A chart no file holds, as a shipped start is, is not given a file's name.
#[test]
fn a_chart_with_no_file_is_not_named_after_one() {
    let win = scenes::Window::open(Boot::charts(compose(
        "data:\n  t:\n    - { x: 1, y: 2 }\n    - { x: 2, y: 3 }\n\
         plot:\n  - mark: dot\n    data: { from: t }\n    x: x\n    y: y\n",
    )));
    says(
        &win,
        "This is a chart opened on its own. Open a data file or a Protocol to list its tables \
         and steps here.",
    );
}
