//! `walk-graph` in the window: degree, reachability, hierarchy paths, closure,
//! and rollup modes, preview live, and keep on Enter / Save / reopen.

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_making(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.making().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_making(win, |win| win.press("u"));
    win.settle_reads();
}

#[test]
fn walk_graph_previews_degree_and_hierarchy_modes_keeps_and_saves() {
    // Prepare a small parent-child table with a root (NULL parent) so
    // `degree`, `hierarchy_paths`, `closure`, and `rollup` all preview live.
    let mut win = OpWindow::on_copy_prepared(WITH_NULLS, |dir| {
        std::fs::write(
            dir.join(WITH_NULLS),
            "node_id,parent_id,amount\n1,,10\n2,1,20\n3,1,30\n4,2,40\n",
        )
        .expect("write hierarchy fixture");
    });
    start_with_key(&mut win, "node_id");
    let draft = win.making().expect("walk-graph draft");
    assert_eq!(draft.long_name, "walk-graph");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("mode"), Some("degree"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"total_degree".to_string()),
        "degree preview columns: {:?}",
        win.grid_columns()
    );

    win.click_text("hierarchy paths");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("hierarchy_paths"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"path".to_string()),
        "hierarchy_paths columns: {:?}",
        win.grid_columns()
    );

    win.click_text("closure");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("closure"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"ancestor".to_string())
            && win.grid_columns().contains(&"descendant".to_string()),
        "closure columns: {:?}",
        win.grid_columns()
    );

    win.click_text("rollup");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("mode"), Some("rollup"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"total".to_string())
            && win.grid_columns().contains(&"descendants".to_string()),
        "rollup columns: {:?}",
        win.grid_columns()
    );

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_graph", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records walk-graph");
    let step_name = format!("{}_graph", win.table());
    assert!(
        win.manifest_steps().contains(&step_name),
        "{:?}",
        win.manifest_steps()
    );

    let reopened = win.reopen();
    assert!(
        reopened.manifest_steps().contains(&step_name),
        "{:?}",
        reopened.manifest_steps()
    );
}

#[test]
fn walk_graph_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1600.0);
    win.cursor_on("house_age");
    until_making(&mut win, |win| {
        win.header_menu("house_age", "Analyse a network");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("house_age");
    until_making(&mut win, |win| win.palette("walk-graph"));
    assert_eq!(win.making(), Some(from_key));
}
