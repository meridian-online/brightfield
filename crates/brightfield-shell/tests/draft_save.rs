//! **Cmd+S saves a draft to its own file in the Protocol's folder.** A picked
//! chart draft is written to `charts/<name>.yaml` and a dashboard draft to
//! `dashboards/<name>.yaml`, each reading the Protocol's tables by name with no
//! path to a copy of their rows. The folder is read again, so the saved chart
//! is a node of the graph and a row of the spine, and it holds the canvas over
//! its table. A draft over a data file not yet saved saves the Protocol first,
//! in the same press. Nothing is written under `panels/`.

use crate::support::scenes;

use std::path::{Path, PathBuf};

use brightfield_engine::RowsAudience;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::{Boot, CanvasHolds};

/// The folder of the Protocol the window holds.
fn folder(win: &scenes::Window) -> PathBuf {
    win.app
        .protocol_model()
        .source()
        .map(|s| s.dir.clone())
        .expect("the Protocol has a folder")
}

/// The table the window holds.
fn table(win: &scenes::Window) -> String {
    win.app
        .protocol_model()
        .table()
        .cloned()
        .expect("the window holds a table")
}

/// Open a draft over the held table with New chart, and pick its cell `cell`.
/// Answers the draft's name.
fn pick(win: &mut scenes::Window, cell: usize) -> String {
    win.press("cmd-alt-n");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Draft { .. }),
        "New chart opened no draft: {:?} {}",
        win.app.canvas_holds(),
        win.said()
    );
    let ctx = win.ctx.clone();
    assert!(
        win.app.pick_suggestion(&ctx, cell),
        "cell {cell} could not be picked: {:?}",
        win.app.four_square_cells()
    );
    win.settle();
    win.app.draft().expect("the draft").name.clone()
}

/// Press Cmd+S and let the frames after it settle.
fn save(win: &mut scenes::Window) {
    win.press("cmd-s");
    win.settle();
}

/// Every file under `dir`, recursively.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

/// The `from:` of each mark in a chart or dashboard file's text.
fn marks_read(text: &str) -> Vec<String> {
    fn walk(node: &serde_yaml::Value, into: &mut Vec<String>) {
        match node {
            serde_yaml::Value::Mapping(map) => {
                for (key, child) in map {
                    if key.as_str() == Some("from") {
                        if let Some(from) = child.as_str() {
                            into.push(from.to_string());
                        }
                    }
                    walk(child, into);
                }
            }
            serde_yaml::Value::Sequence(items) => items.iter().for_each(|v| walk(v, into)),
            _ => {}
        }
    }
    let doc: serde_yaml::Value = serde_yaml::from_str(text).expect("the file is YAML");
    let mut reads = Vec::new();
    walk(&doc, &mut reads);
    reads
}

/// The file a draft named `name` of `folder` was saved to, read.
fn saved_text(dir: &Path, folder: &str, name: &str) -> String {
    let file = dir.join(folder).join(format!("{name}.yaml"));
    std::fs::read_to_string(&file).unwrap_or_else(|e| {
        panic!(
            "{} was not written ({e}): {:?}",
            file.display(),
            files_under(dir)
        )
    })
}

#[test]
fn cmd_s_writes_the_draft_chart_to_charts_reading_its_table_by_name() {
    let mut win = scenes::two_tables("bynamechart", &[]);
    let dir = folder(&win);
    let name = pick(&mut win, 0);
    save(&mut win);
    let text = saved_text(&dir, "charts", &name);
    brightfield_spec::parse_spec(&text, brightfield_spec::Format::Yaml)
        .unwrap_or_else(|e| panic!("the saved chart does not parse: {e}\n{text}"));
    assert!(!text.contains("file:"), "the chart names a file:\n{text}");
    assert!(
        !text.contains(&*dir.to_string_lossy()),
        "the chart holds a path into its folder:\n{text}"
    );
    let reads = marks_read(&text);
    assert!(!reads.is_empty(), "the chart has no mark:\n{text}");
    assert!(
        reads.iter().all(|from| from == "prices"),
        "the marks read {reads:?}:\n{text}"
    );
}

#[test]
fn the_saved_chart_is_a_spine_row_and_holds_the_canvas() {
    let mut win = scenes::two_tables("spinerow", &[]);
    let held = table(&win);
    let name = pick(&mut win, 0);
    save(&mut win);
    for _ in 0..3 {
        win.settle();
    }
    let model = win.app.protocol_model();
    let node = brightfield_protocol::chart_file::chart_node_id(&model.protocol, &name);
    assert!(model.is_chart_node(&node), "{node} is no node of the graph");
    assert!(
        model.charts_reading(&held).contains(&node),
        "{node} does not read {held}"
    );
    assert_eq!(model.held_chart(), Some(&node));
    assert!(win.app.draft().is_none(), "the draft stayed after its save");
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: node.clone(),
            table: held,
        },
        "{}",
        win.said()
    );
    win.expand_spine();
    assert!(
        win.app
            .spine_rows()
            .iter()
            .any(|r| r.role == SpineRole::Asset && r.label == name),
        "the spine has no row for {name}: {:?}",
        win.app
            .spine_rows()
            .iter()
            .map(|r| (r.role, r.label.clone()))
            .collect::<Vec<_>>()
    );
    assert!(
        !win.app.chart_doc().has_unsaved_work(),
        "the saved chart is still unsaved"
    );
}

#[test]
fn cmd_s_on_a_draft_dashboard_writes_dashboards() {
    let mut win = scenes::two_tables("draftdash", &[]);
    let dir = folder(&win);
    let name = pick(&mut win, 3);
    assert_ne!(name, "prices", "the dashboard took its table's name");
    save(&mut win);
    let text = saved_text(&dir, "dashboards", &name);
    assert!(
        !text.contains("file:"),
        "the dashboard names a file:\n{text}"
    );
    assert!(!dir.join("charts").join(format!("{name}.yaml")).exists());
    let model = win.app.protocol_model();
    let node = brightfield_protocol::chart_file::saved_dashboard_id(&model.protocol, &name);
    assert_eq!(model.held_chart(), Some(&node), "{}", win.said());
}

/// **A saved dashboard draft is read back as the page it drew**: the draft
/// composes every plot, and the file its Save wrote, read back and held,
/// composes the same plots, every one.
#[test]
fn a_saved_dashboard_draft_reads_back_as_the_whole_page_it_drew() {
    let mut win = scenes::data_file();
    pick(&mut win, 3);
    let paths = |win: &scenes::Window| -> Vec<String> {
        win.app
            .chart_doc()
            .composed
            .plots
            .iter()
            .map(|p| p.path.clone())
            .collect()
    };
    let drawn = paths(&win);
    assert!(drawn.len() > 1, "fixture check: the dashboard has tiles");
    assert_eq!(win.app.chart_doc().composed_plots(), drawn.len());
    save(&mut win);
    assert!(
        win.app.draft().is_none(),
        "the Save kept the draft: {}",
        win.said()
    );
    assert_eq!(paths(&win), drawn, "the saved file drew another page");
    assert_eq!(
        win.app.chart_doc().composed_plots(),
        drawn.len(),
        "the saved file composed a part of its page"
    );
}

#[test]
fn a_draft_saved_over_a_data_file_saves_the_protocol_first() {
    let mut win = scenes::two_tables_unsaved("savefirst");
    let dir = folder(&win);
    assert!(
        !dir.join("arcform.yaml").is_file(),
        "the data file's Protocol was saved before the test"
    );
    let name = pick(&mut win, 0);
    save(&mut win);
    assert!(
        dir.join("arcform.yaml").is_file(),
        "the Protocol was not saved: {}",
        win.said()
    );
    let text = saved_text(&dir, "charts", &name);
    assert!(!text.contains("file:"), "{text}");
}

#[test]
fn a_second_draft_of_the_same_kind_takes_the_next_name() {
    let mut win = scenes::two_tables("nextname", &[]);
    let dir = folder(&win);
    let first = pick(&mut win, 0);
    save(&mut win);
    let second = pick(&mut win, 0);
    assert_eq!(second, format!("{first}_2"));
    save(&mut win);
    saved_text(&dir, "charts", &first);
    saved_text(&dir, "charts", &second);
    let model = win.app.protocol_model();
    let node = brightfield_protocol::chart_file::chart_node_id(&model.protocol, &second);
    assert_eq!(model.held_chart(), Some(&node));
}

#[test]
fn nothing_is_written_under_panels() {
    let mut win = scenes::two_tables("nopanels", &[]);
    let dir = folder(&win);
    pick(&mut win, 0);
    save(&mut win);
    pick(&mut win, 3);
    save(&mut win);
    assert!(
        !dir.join("panels").exists(),
        "a Save wrote under panels/: {:?}",
        files_under(&dir)
    );
}

/// A data file with a date-and-time column, opened on its dashboard.
fn timestamp_file() -> scenes::Window {
    let dir = scenes::scratch()
        .join("input")
        .join(format!("events-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder");
    let csv = dir.join("events.csv");
    let mut text = String::from("seen,price\n");
    for day in 1..=28 {
        text.push_str(&format!("2024-02-{day:02} 10:00:00,{}\n", day * 3));
    }
    std::fs::write(&csv, text).expect("the data file");
    let mut win = scenes::Window::open(Boot::empty());
    win.open_path(&csv);
    assert!(win.app.chart_doc().is_live(), "{}", win.said());
    win
}

#[test]
fn a_saved_dashboard_reading_its_table_through_a_query_draws_when_read_again() {
    let mut win = timestamp_file();
    let dir = folder(&win);
    let held = table(&win);
    let name = pick(&mut win, 3);
    save(&mut win);
    let text = saved_text(&dir, "dashboards", &name);
    assert!(!text.contains("file:"), "{text}");
    assert!(
        !text.contains(&*dir.to_string_lossy()),
        "the dashboard holds a path into its folder:\n{text}"
    );
    let model = win.app.protocol_model();
    let node = brightfield_protocol::chart_file::saved_dashboard_id(&model.protocol, &name);
    assert!(
        model.charts_reading(&held).contains(&node),
        "the saved dashboard reads no table:\n{text}"
    );
    assert_eq!(model.held_chart(), Some(&node), "{}", win.said());
    let doc = win.app.chart_doc();
    assert!(!doc.composed.plots.is_empty(), "nothing is drawn");
    assert!(
        doc.composed.mark_faults.is_empty(),
        "{:?}",
        doc.composed.mark_faults
    );
    let rows = win
        .app
        .chart_doc_mut()
        .live_coordinator()
        .expect("a live session")
        .session()
        .step_rows_count(0, RowsAudience::Reader)
        .expect("the first mark counts its rows");
    assert!(rows > 0, "the dashboard read again draws no rows");
}
