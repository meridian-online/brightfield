//! **The Versions panel lists the Protocol's own versions** and steps back to
//! one, by key and by click. A step's SQL goes back with it, and a second step
//! back undoes the first.

use std::path::PathBuf;

use crate::support::{hand_written, scenes};
use brightfield_engine::RowsView;
use brightfield_protocol::HistoryStore;
use brightfield_shell::versions::{Listing, Row};
use brightfield_shell::window::Boot;

/// A Protocol of one source with a step saved into it, listing the versions arc
/// records.
fn with_a_step() -> (scenes::Window, String) {
    let mut win = scenes::data_file();
    // arc's own store, which the scenes point into their scratch folder.
    win.app.set_history(Some(HistoryStore::Arcform));
    let table = win.table.clone().expect("the scene's table");
    win.key(egui::Key::Space);
    win.type_text(&format!(
        "select house_age, count(*) as n from {table} group by house_age"
    ));
    assert!(win
        .app
        .finish_typed_reads(std::time::Duration::from_secs(60)));
    win.chord(egui::Modifiers::COMMAND, egui::Key::Enter);
    let step = win
        .app
        .chart_doc()
        .typed_steps()
        .last()
        .expect("a statement is kept")
        .name
        .clone();
    win.press("cmd-s");
    assert!(steps(&win).contains(&step), "not saved: {}", win.said());
    (win, step)
}

fn folder(win: &scenes::Window) -> PathBuf {
    win.app.held_protocol_dir().expect("a Protocol's folder")
}

fn steps(win: &scenes::Window) -> Vec<String> {
    let text = std::fs::read_to_string(folder(win).join("arcform.yaml")).expect("the manifest");
    brightfield_protocol::protocol_history::step_names(&text).expect("the manifest reads")
}

fn listed(win: &scenes::Window) -> Vec<Row> {
    match win.app.chart_doc().versions().listing() {
        Listing::Listed { rows, .. } => rows.clone(),
        other => panic!("no versions are listed: {other:?}; {}", win.said()),
    }
}

/// Move the cursor onto the newest version that does not hold `step`.
fn cursor_before(win: &mut scenes::Window, step: &str) {
    let store = HistoryStore::Arcform;
    let file = folder(win).join("arcform.yaml");
    let at = listed(win)
        .iter()
        .position(|row| {
            let text = store.read_version(&file, &row.id).expect("its text");
            !text.contains(step)
        })
        .expect("a version from before the step");
    for _ in 0..=at {
        win.press("j");
    }
    let on = win.app.chart_doc().versions().cursor_row().map(|(i, _)| i);
    assert_eq!(on, Some(at));
}

#[test]
fn the_protocols_versions_are_listed_and_enter_steps_back_and_forward() {
    let (mut win, step) = with_a_step();
    let sql: Vec<PathBuf> = std::fs::read_dir(folder(&win).join("models"))
        .expect("the models folder")
        .map(|f| f.unwrap().path())
        .filter(|p| p.to_string_lossy().contains(step.as_str()))
        .collect();
    assert_eq!(sql.len(), 1, "the step's one SQL file: {sql:?}");

    win.choose("open-protocol-versions");
    assert_eq!(win.applied, ["open-protocol-versions"]);
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    let rows = listed(&win);
    assert_eq!(rows[0].changed, format!("{step} added"), "{rows:?}");

    cursor_before(&mut win, &step);
    win.press("enter");
    win.settle();
    assert!(!steps(&win).contains(&step), "{}", win.said());
    assert!(!sql[0].exists(), "the step's SQL was left behind");
    assert!(
        !win.app.has_unsaved_work(),
        "a step back leaves nothing to save"
    );

    // The version replaced is listed, so the same gesture brings the step back.
    let rows = listed(&win);
    let file = folder(&win).join("arcform.yaml");
    let at = rows
        .iter()
        .position(|row| {
            HistoryStore::Arcform
                .read_version(&file, &row.id)
                .is_ok_and(|text| text.contains(&step))
        })
        .expect("the version with the step");
    for _ in 0..=at {
        win.press("j");
    }
    win.press("enter");
    win.settle();
    assert!(steps(&win).contains(&step), "{}", win.said());
    assert!(sql[0].is_file(), "the step came back without its SQL");
}

#[test]
fn the_switch_and_step_back_are_clicks_too() {
    let (mut win, step) = with_a_step();
    win.choose("open-chart-versions");
    win.settle();
    // With no chart version recorded the panel is empty and offers the switch
    // as its button; the key and the command are the same verb.
    match win.app.chart_doc().versions().switch_drawn() {
        Some(at) => win.click(at.center()),
        None => {
            let label = brightfield_shell::versions::SHOW_PROTOCOLS_VERSIONS;
            let at = win
                .drawn
                .iter()
                .find(|(_, text)| text == label)
                .map(|(rect, _)| rect.center())
                .expect("the empty panel offers the Protocol's versions");
            win.click(at);
        }
    }
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    cursor_before(&mut win, &step);
    let button = win
        .app
        .chart_doc()
        .versions()
        .step_back_drawn()
        .expect("the Step back control");
    // The Save's confirmation toast stands over the foot of the window until it
    // expires.
    win.wait(10.0);
    win.click(button.center());
    win.settle();
    assert!(!steps(&win).contains(&step), "{}", win.said());
}

#[test]
fn unsaved_work_is_kept_and_the_step_back_refused() {
    let (mut win, step) = with_a_step();
    win.choose("open-protocol-versions");
    win.settle();
    win.app.chart_doc_mut().apply_grid_view(RowsView {
        condition: Some("house_age > 40".to_owned()),
        order: None,
    });
    win.settle();
    assert!(win.app.has_unsaved_work());
    cursor_before(&mut win, &step);
    win.press("enter");
    assert!(
        steps(&win).contains(&step),
        "stepped back over unsaved work"
    );
    assert!(win.app.has_unsaved_work(), "the unsaved work was lost");
}

#[test]
fn p_goes_between_the_charts_versions_and_the_protocols() {
    let (mut win, _) = with_a_step();
    win.choose("open-protocol-versions");
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
    win.press("p");
    assert_eq!(win.answered, ["open-protocol-versions"]);
    assert!(!win.app.chart_doc().versions().lists_protocol());

    // A press on a cell gives the grid its keys back, with the panel still open.
    assert!(
        scenes::click_a_grid_cell(&mut win),
        "no cell took the click"
    );
    win.press("j");
    assert_eq!(win.answered, ["move-cursor-down"]);
}

/// A hand-written Protocol's graph holds no chart, so there is nothing to switch
/// to and the panel stays on the Protocol's versions.
#[test]
fn with_no_chart_to_list_there_is_no_switch() {
    scenes::scratch();
    let folder = hand_written::fixture("several_statements");
    let mut win = scenes::Window::open(Boot::empty());
    let ctx = win.ctx.clone();
    win.app
        .open_protocol_path(&ctx, &folder.path().to_string_lossy());
    win.settle();
    win.app.set_history(Some(HistoryStore::Arcform));
    win.choose("open-protocol-versions");
    win.settle();
    let versions = win.app.chart_doc().versions();
    assert!(
        versions.lists_protocol(),
        "{:?}; {:?}; {}",
        versions.listing(),
        win.app.menu_said(),
        win.said()
    );
    assert!(!versions.has_both());
    assert_eq!(versions.switch_drawn(), None);
    win.press("p");
    win.settle();
    assert!(win.app.chart_doc().versions().lists_protocol());
}
