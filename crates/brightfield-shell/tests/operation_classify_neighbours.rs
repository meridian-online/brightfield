//! `classify-neighbours` in the window: spine pick for the required `train`
//! table, live preview across `classify` and `regress` tasks, Keep on Enter,
//! Save, and reopen.

use crate::support::operations::OpWindow;

const WITH_NULLS: &str = "with_nulls.csv";

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("spine pick never opened");
}

fn wait_for_pick_columns(win: &mut OpWindow) {
    for _ in 0..200 {
        win.run(Vec::new());
        if win
            .app
            .spine_pick()
            .and_then(|pick| pick.under_cursor())
            .is_some_and(|c| c.columns.is_some())
        {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("candidate columns never loaded");
}

fn with_second_table() -> (OpWindow, String) {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    // Keep a hide-column step so the Protocol holds a second table (`train`).
    win.cursor_on("order");
    for _ in 0..600 {
        win.press("-");
        if !win.kept().is_empty() || !reading_description(&win) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        win.run(Vec::new());
    }
    win.settle_reads();
    win.settle();
    let train_table = format!("{}_without_order", win.table());
    assert_eq!(win.kept().len(), 1);
    assert_eq!(win.kept()[0].name, train_table);

    let base = win.table();
    win.show_grid_of(&base);
    win.focus_grid();
    win.cursor_on("house_age");
    (win, train_table)
}

#[test]
fn classify_neighbours_picks_train_table_previews_live_keeps_and_saves() {
    let (win, train_table) = with_second_table();
    let mut win = win.with_height(1600.0);
    until_picking(&mut win, |win| win.press("]"));
    wait_for_pick_columns(&mut win);
    win.key(egui::Key::Enter);
    win.settle_reads();

    let draft = win.making().expect("classify-neighbours draft");
    assert_eq!(draft.long_name, "classify-neighbours");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(
        draft.reads,
        vec![("train".to_string(), train_table.clone())]
    );
    assert_eq!(draft.value("label_column"), Some("city"));
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"predicted".to_string()),
        "knn preview columns: {:?}",
        win.grid_columns()
    );

    // Toggle distance weights and standardise, keeping preview live.
    win.click_text("inverse distance");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("weights"), Some("distance"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("Standardise features");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("standardise"), Some("true"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 2, "{:?}", win.said());
    let expected_name = format!("{}_classified_{train_table}", win.table());
    assert_eq!(kept[1].name, expected_name);
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records classify-neighbours");
    assert!(
        win.manifest_steps().contains(&expected_name),
        "{:?}",
        win.manifest_steps()
    );

    let reopened = win.reopen();
    assert!(
        reopened.manifest_steps().contains(&expected_name),
        "{:?}",
        reopened.manifest_steps()
    );
}

#[test]
fn classify_neighbours_starts_from_header_menu_and_palette_with_the_same_draft() {
    let (mut win, _) = with_second_table();
    until_picking(&mut win, |win| win.press("]"));
    wait_for_pick_columns(&mut win);
    win.key(egui::Key::Enter);
    win.settle();
    let from_key = win.making().expect("draft from key");

    let (win, _) = with_second_table();
    let mut win = win.with_height(1600.0);
    win.cursor_on("house_age");
    until_picking(&mut win, |win| {
        win.header_menu("house_age", "Classify by nearest neighbours");
    });
    wait_for_pick_columns(&mut win);
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.making(), Some(from_key.clone()));

    let (mut win, _) = with_second_table();
    until_picking(&mut win, |win| win.palette("classify-neighbours"));
    wait_for_pick_columns(&mut win);
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.making(), Some(from_key));
}
