//! **A chart can be renamed, and the dashboards that name it follow.** Rename
//! chart (⇧F2) opens a name field over the chart on the canvas. A saved
//! chart's file is moved to the new name, each dashboard arranging it is
//! rewritten to name it so, and its spine row reads the new name. A new chart
//! not saved yet takes the name its Save writes, and nothing is written. A
//! refused name says why and leaves everything as it was. Over the table's own
//! generated dashboard, Rename chart is greyed and says why.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_keys::Availability;
use brightfield_shell::protocol::SpineRole;
use brightfield_shell::window::CanvasHolds;

const RENAME_CHART: &str = "rename-chart";

const PLOT_OVER_PRICES: &str =
    "plot:\n  - mark: dot\n    data: { from: prices }\n    x: price\n    y: beds\n";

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

/// The two tables with a saved chart `a`, a dashboard `d` arranging it, and
/// `a` open on the canvas through the Which chart sheet.
fn chart_a_open(stem: &str, more: &[(&str, &str)]) -> scenes::Window {
    let mut files = vec![
        ("charts/a.yaml", PLOT_OVER_PRICES),
        ("dashboards/d.yaml", "vconcat:\n  - chart: a\n"),
    ];
    files.extend_from_slice(more);
    let mut win = scenes::two_tables(stem, &files);
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    assert_eq!(win.app.open_overlay(), Some("which-chart"));
    let at = win
        .app
        .which_chart_choices()
        .and_then(|rows| rows.iter().position(|r| r == "a · chart"))
        .expect("the sheet offers a");
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
    let proto = win.app.protocol_model().protocol.clone();
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node: format!("chart.{proto}.a"),
            table: opened(),
        },
        "{}",
        win.said()
    );
    win
}

/// Press ⇧F2, type `name` into the field it opens, and press Enter.
fn rename_by_key(win: &mut scenes::Window, name: &str) {
    win.press("shift-f2");
    assert_eq!(win.answered, [RENAME_CHART], "{}", win.said());
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    win.chord(egui::Modifiers::COMMAND, egui::Key::A);
    win.type_text(name);
    win.key(egui::Key::Enter);
    win.settle();
}

#[test]
fn the_renamed_charts_spine_row_reads_the_new_name() {
    let mut win = chart_a_open("renamerow", &[]);
    let dir = folder(&win);
    rename_by_key(&mut win, "spread");
    assert_eq!(win.app.open_overlay(), None, "{}", win.said());
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
    assert!(!dir.join("charts/a.yaml").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: spread\n"
    );
    let proto = win.app.protocol_model().protocol.clone();
    let node = format!("chart.{proto}.spread");
    assert_eq!(win.app.protocol_model().held_chart(), Some(&node));
    assert_eq!(
        win.app.canvas_holds(),
        &CanvasHolds::Dashboard {
            node,
            table: opened(),
        }
    );
    let rows: Vec<String> = win
        .app
        .spine_rows()
        .iter()
        .filter(|r| r.role == SpineRole::Asset)
        .map(|r| r.label.clone())
        .collect();
    assert!(rows.iter().any(|r| r == "spread"), "{rows:?}");
    assert!(!rows.iter().any(|r| r == "a"), "{rows:?}");
}

#[test]
fn a_name_taken_in_the_folder_is_refused_with_a_sentence() {
    let mut win = chart_a_open("renametaken", &[("charts/b.yaml", PLOT_OVER_PRICES)]);
    let dir = folder(&win);
    let ctx = win.ctx.clone();
    let refused = win
        .app
        .rename_chart(&ctx, "b")
        .expect_err("b is taken in charts/");
    assert!(refused.contains("already holds b.yaml"), "{refused}");
    assert!(dir.join("charts/a.yaml").is_file(), "a was moved");
    assert_eq!(
        std::fs::read_to_string(dir.join("dashboards/d.yaml")).expect("d"),
        "vconcat:\n  - chart: a\n"
    );

    // From the field, the sentence is said where the name is typed, and the
    // field stays open for another.
    rename_by_key(&mut win, "b");
    assert_eq!(win.app.open_overlay(), Some("rename-chart"));
    assert!(
        win.drawn
            .iter()
            .any(|(_, t)| t.contains("already holds b.yaml")),
        "the field does not say why"
    );
}

#[test]
fn renaming_a_draft_writes_nothing_and_the_save_uses_the_new_name() {
    let mut win = scenes::two_tables("renamedraft", &[]);
    let dir = folder(&win);
    win.press("cmd-alt-n");
    let ctx = win.ctx.clone();
    assert!(win.app.pick_suggestion(&ctx, 0));
    win.settle();
    let renamed = win.app.rename_chart(&ctx, "spread").expect("the rename");
    assert_eq!(renamed, "spread");
    assert_eq!(win.app.draft().map(|d| d.name.as_str()), Some("spread"));
    assert!(
        !dir.join("charts").exists(),
        "the draft's rename wrote a file"
    );
    win.press("cmd-s");
    win.settle();
    assert!(dir.join("charts/spread.yaml").is_file(), "{}", win.said());
}

#[test]
fn rename_chart_is_greyed_over_the_tables_own_dashboard() {
    let mut win = scenes::two_tables("renamegrey", &[]);
    let Some(Availability::Missing(sentence)) = win.app.availability_of(RENAME_CHART) else {
        panic!(
            "Rename chart reads {:?} over the generated dashboard",
            win.app.availability_of(RENAME_CHART)
        );
    };
    assert_eq!(
        sentence,
        "Rename chart needs a new or saved chart on the canvas."
    );
    let toasts = win.app.toasts().len();
    win.press("shift-f2");
    assert!(win.answered.is_empty(), "{:?}", win.answered);
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.toasts().len() > toasts, "nothing said why");
}

/// A dashboard that cannot be written does not keep the window on the chart's
/// old file: the window follows the renamed file and says which dashboard did
/// not follow.
/// Makes a file writable again when dropped, so a failed assertion leaves no
/// read-only file behind.
#[cfg(unix)]
struct Restore(std::path::PathBuf);

#[cfg(unix)]
impl Drop for Restore {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o644));
    }
}

#[cfg(unix)]
#[test]
fn a_dashboard_that_cannot_follow_leaves_the_window_on_the_renamed_file() {
    use std::os::unix::fs::PermissionsExt;
    let mut win = chart_a_open("renamestuck", &[]);
    let dir = folder(&win);
    let d = dir.join("dashboards/d.yaml");
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o444)).expect("read-only");
    let restore = Restore(d.clone());
    let ctx = win.ctx.clone();
    let toasts = win.app.toasts().len();
    let renamed = win.app.rename_chart(&ctx, "spread");
    drop(restore);
    assert_eq!(renamed.as_deref(), Ok("spread"));
    win.settle();
    assert!(dir.join("charts/spread.yaml").is_file());
    let spec = win
        .app
        .chart_doc()
        .spec_path
        .clone()
        .expect("the chart names its file");
    assert!(spec.ends_with("charts/spread.yaml"), "{}", spec.display());
    let proto = win.app.protocol_model().protocol.clone();
    assert_eq!(
        win.app.protocol_model().held_chart(),
        Some(&format!("chart.{proto}.spread"))
    );
    assert!(
        win.app.toasts().len() > toasts,
        "nothing said d.yaml did not follow"
    );
}
