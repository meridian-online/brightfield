//! `map-schema` in the window: fit columns to a target schema, add a new
//! target column, toggle try_cast / keep_unmapped, preview live, and keep on
//! Enter / Save.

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
    until_making(win, |win| win.press("m"));
    win.settle_reads();
}

#[test]
fn map_schema_adds_column_toggles_options_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("map-schema draft");
    assert_eq!(draft.long_name, "map-schema");
    assert_eq!(draft.on, Some(win.table()));
    assert!(
        draft
            .value("mapping")
            .is_some_and(|m| m.contains("\"city\"")),
        "{:?}",
        draft.value("mapping")
    );
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert_eq!(win.grid_columns().len(), 4, "{:?}", win.grid_columns());

    // Add a new target column via `+ Add column`.
    win.click_text("+ Add column");
    win.settle_reads();
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().iter().any(|c| c == "new_column"),
        "{:?}",
        win.grid_columns()
    );

    // Toggle `try_cast`.
    win.click_text("try_cast (null on error)");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("try_cast"), Some("true"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_mapped", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records map-schema");
    assert!(
        win.manifest_steps().iter().any(|s| s.ends_with("_mapped")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn map_schema_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1400.0);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Fit columns to a layout");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("map-schema"));
    assert_eq!(win.making(), Some(from_key));
}
