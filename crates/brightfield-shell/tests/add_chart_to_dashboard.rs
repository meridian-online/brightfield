//! **A saved chart can be added to a dashboard.** Add to dashboard (⇧⌘D)
//! opens a list over the saved chart on the canvas: the dashboards the window
//! has open first, then the Protocol's other dashboards, then New dashboard.
//! The one taken gets the chart as a row at the foot of its page, the folder
//! is read again so the graph draws the chart's edge to it, and the chart stays
//! on the canvas. A dashboard that already arranges the chart is refused with
//! a sentence, and over anything but a saved chart the command is greyed and
//! says why.

use crate::support::scenes;

use brightfield_keys::Availability;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::CanvasHolds;

const ADD_TO_DASHBOARD: &str = "add-chart-to-dashboard";

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

const PLOT_OVER_BANDS: &str =
    "plot:\n  - mark: dot\n    data: { from: price_bands }\n    x: band\n    y: n\n";

fn opened() -> String {
    scenes::TWO_TABLES_OPENED.to_string()
}

fn folder(win: &scenes::Window) -> std::path::PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("a folder")
}

/// Open the chart or dashboard whose Which chart row reads `row`, over the
/// table the Protocol opened as.
fn open_through_which_chart(win: &mut scenes::Window, row: &str) {
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(
        win.app.open_overlay(),
        Some("which-chart"),
        "{}",
        win.said()
    );
    let rows = win.app.which_chart_choices().expect("the sheet's rows");
    let at = rows
        .iter()
        .position(|r| r == row)
        .unwrap_or_else(|| panic!("the sheet offers no {row}: {rows:?}"));
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
}

/// The two tables with a saved chart `a` over `prices` open on the canvas,
/// and each of `more` written into the folder first.
fn chart_a_open(stem: &str, more: &[(&str, &str)]) -> scenes::Window {
    let mut files = vec![("charts/a.yaml", PLOT_OVER_PRICES)];
    files.extend_from_slice(more);
    let mut win = scenes::two_tables(stem, &files);
    open_through_which_chart(&mut win, "a · chart");
    assert_eq!(win.app.canvas_holds(), &chart_a(&win), "{}", win.said());
    assert_eq!(
        win.app.availability_of(ADD_TO_DASHBOARD),
        Some(Availability::Available),
        "{}",
        win.said()
    );
    win
}

fn chart_a(win: &scenes::Window) -> CanvasHolds {
    let proto = win.app.protocol_model().protocol.clone();
    CanvasHolds::Dashboard {
        node: format!("chart.{proto}.a"),
        table: opened(),
    }
}

fn dashboard_node(win: &scenes::Window, name: &str) -> String {
    let proto = win.app.protocol_model().protocol.clone();
    format!("dashboard.{proto}.{name}")
}

/// Press ⇧⌘D, move to the row reading `row`, and press Enter.
fn add_by_key(win: &mut scenes::Window, row: &str) {
    win.press("cmd-shift-d");
    assert_eq!(win.answered, [ADD_TO_DASHBOARD], "{}", win.said());
    assert_eq!(win.app.open_overlay(), Some("add-to-dashboard"));
    let rows = win.app.add_to_dashboard_choices().expect("the list's rows");
    let at = rows
        .iter()
        .position(|r| r == row)
        .unwrap_or_else(|| panic!("the list offers no {row}: {rows:?}"));
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
}

#[test]
fn the_chart_goes_on_a_row_at_the_foot_of_the_dashboard_picked() {
    let mut win = chart_a_open(
        "addpick",
        &[
            ("charts/b.yaml", PLOT_OVER_BANDS),
            ("dashboards/d.yaml", "# bands\nvconcat:\n  - chart: b\n"),
            ("dashboards/e.yaml", "vconcat:\n  - chart: b\n"),
        ],
    );
    let dir = folder(&win);
    let d = dashboard_node(&win, "d");
    assert!(
        !win.app
            .protocol_model()
            .charts_reading(&opened())
            .contains(&d),
        "d reads prices before a is added to it"
    );
    win.press("cmd-shift-d");
    assert_eq!(
        win.app.add_to_dashboard_choices(),
        Some(vec![
            "d".to_string(),
            "e".to_string(),
            "New dashboard".to_string()
        ])
    );
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);

    add_by_key(&mut win, "d");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "# bands\nvconcat:\n  - chart: b\n  - chart: a\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/e.yaml")).expect("e"),
        "vconcat:\n  - chart: b\n"
    );
    // The graph was read again: d now reads prices through a.
    assert!(
        win.app
            .protocol_model()
            .charts_reading(&opened())
            .contains(&d),
        "the graph has no edge from a to d"
    );
    // The chart stays on the canvas.
    assert_eq!(win.app.canvas_holds(), &chart_a(&win), "{}", win.said());
    let proto = win.app.protocol_model().protocol.clone();
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&format!("chart.{proto}.a"))
    );
}

#[test]
fn the_tables_own_saved_dashboard_is_not_offered() {
    let mut win = chart_a_open(
        "addowntable",
        &[
            ("dashboards/prices.yaml", "vconcat:\n  - chart: a\n"),
            ("dashboards/d.yaml", "vconcat:\n  - chart: b\n"),
        ],
    );
    win.press("cmd-shift-d");
    assert_eq!(
        win.app.add_to_dashboard_choices(),
        Some(vec!["d".to_string(), "New dashboard".to_string()])
    );
    win.key(egui::Key::Escape);
    win.settle();
    let ctx = win.ctx.clone();
    let refused = win
        .app
        .add_chart_to_dashboard(&ctx, Some("prices"))
        .expect_err("the table's own page is refused");
    assert!(refused.contains("a table's own dashboard"), "{refused}");
}

#[test]
fn a_dashboard_open_as_a_place_is_listed_first() {
    let mut win = scenes::two_tables(
        "addopen",
        &[
            ("charts/a.yaml", PLOT_OVER_PRICES),
            ("charts/b.yaml", PLOT_OVER_PRICES),
            ("dashboards/c.yaml", "vconcat:\n  - chart: b\n"),
            ("dashboards/z.yaml", "vconcat:\n  - chart: b\n"),
        ],
    );
    open_through_which_chart(&mut win, "z · dashboard");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: dashboard_node(&win, "z"),
            table: opened(),
        },
        "{}",
        win.said()
    );
    open_through_which_chart(&mut win, "a · chart");
    assert_eq!(win.app.canvas_holds(), &chart_a(&win), "{}", win.said());
    win.press("cmd-shift-d");
    assert_eq!(
        win.app.add_to_dashboard_choices(),
        Some(vec![
            "z · open".to_string(),
            "c".to_string(),
            "New dashboard".to_string()
        ])
    );
}

#[test]
fn new_dashboard_writes_one_arranging_the_chart_and_the_spine_lists_it() {
    let mut win = chart_a_open("addnew", &[]);
    let dir = folder(&win);
    add_by_key(&mut win, "New dashboard");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/a_dashboard.yaml")).expect("the new file"),
        "vconcat:\n  - chart: a\n"
    );
    let node = dashboard_node(&win, "a_dashboard");
    assert!(
        win.app
            .protocol_model()
            .charts_reading(&opened())
            .contains(&node),
        "the graph has no new dashboard"
    );
    win.expand_spine();
    let rows: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|r| r.role == SpineRole::Asset)
        .map(|r| r.label.clone())
        .collect();
    assert!(rows.iter().any(|r| r == "a_dashboard"), "{rows:?}");
    assert_eq!(win.app.canvas_holds(), &chart_a(&win), "{}", win.said());
}

#[test]
fn a_dashboard_already_arranging_the_chart_is_refused_with_a_sentence() {
    let mut win = chart_a_open(
        "addtwice",
        &[("dashboards/d.yaml", "vconcat:\n  - chart: a\n")],
    );
    let dir = folder(&win);
    let ctx = win.ctx.clone();
    let refused = win
        .app
        .add_chart_to_dashboard(&ctx, Some("d"))
        .expect_err("d arranges a already");
    assert_eq!(refused, "d already arranges a.");

    // From the list, the sentence is said under it, and it stays open.
    add_by_key(&mut win, "d");
    assert_eq!(win.app.open_overlay(), Some("add-to-dashboard"));
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains("d already arranges a.")),
        "the list does not say why"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: a\n"
    );
}

#[test]
fn add_to_dashboard_is_greyed_over_the_tables_own_dashboard_and_a_dashboard() {
    let mut win = scenes::two_tables(
        "addgrey",
        &[
            ("charts/a.yaml", PLOT_OVER_PRICES),
            ("dashboards/d.yaml", "vconcat:\n  - chart: a\n"),
        ],
    );
    let sentence = "Add to dashboard needs a saved chart. Save this chart, or open a saved one.";
    assert_eq!(
        win.app.availability_of(ADD_TO_DASHBOARD),
        Some(Availability::Missing(sentence.to_string())),
        "over the generated dashboard"
    );
    let toasts = win.app.toasts().len();
    win.press("cmd-shift-d");
    assert!(win.answered.is_empty(), "{:?}", win.answered);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.toasts().len() > toasts, "nothing said why");

    open_through_which_chart(&mut win, "d · dashboard");
    assert_eq!(
        win.app.availability_of(ADD_TO_DASHBOARD),
        Some(Availability::Missing(sentence.to_string())),
        "over a saved dashboard"
    );
}

#[test]
fn a_protocol_whose_folder_has_gone_is_not_made_again() {
    let mut win = chart_a_open(
        "addgone",
        &[("dashboards/d.yaml", "vconcat:\n  - chart: b\n")],
    );
    let dir = folder(&win);
    let elsewhere = dir.with_file_name(format!(
        "{}-moved",
        dir.file_name().and_then(|n| n.to_str()).expect("a name")
    ));
    std::fs::rename(&dir, &elsewhere).expect("the folder moves");
    let ctx = win.ctx.clone();
    let refused = win
        .app
        .add_chart_to_dashboard(&ctx, None)
        .expect_err("a gone folder is refused");
    assert_eq!(refused, brightfield_shell::window::FOLDER_GONE_TITLE);
    assert!(
        win.app.add_chart_to_dashboard(&ctx, Some("d")).is_err(),
        "an existing dashboard of a gone folder is refused too"
    );
    win.settle();
    assert!(!dir.exists(), "the folder was made again");
    assert!(
        win.app
            .notifications()
            .iter()
            .any(|n| n.title == brightfield_shell::window::FOLDER_GONE_TITLE),
        "the window does not say the folder is gone: {}",
        win.said()
    );
    let _ = std::fs::rename(&elsewhere, &dir);
}

#[test]
fn opening_another_document_closes_the_list() {
    let mut win = chart_a_open(
        "addswap",
        &[("dashboards/d.yaml", "vconcat:\n  - chart: b\n")],
    );
    let dir = folder(&win);
    win.press("cmd-shift-d");
    assert!(win.app.add_to_dashboard_choices().is_some());
    let other = dir.with_file_name(format!(
        "{}-other",
        dir.file_name().and_then(|n| n.to_str()).expect("a name")
    ));
    std::fs::create_dir_all(&other).expect("the other file's folder");
    let data = other.join("other.csv");
    std::fs::write(&data, "x,y\n1,2\n3,4\n").expect("the other file writes");
    let ctx = win.ctx.clone();
    win.app.open_data_file(&ctx, &data.to_string_lossy());
    win.settle();
    assert_eq!(win.app.add_to_dashboard_choices(), None, "{}", win.said());
    assert_eq!(win.app.open_overlay(), None);
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: b\n"
    );
    let _ = std::fs::remove_dir_all(&other);
}
