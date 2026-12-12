//! `cluster-values` in the window: group near-duplicate text values by
//! fingerprint, Soundex, or Levenshtein distance, switch outputs, preview
//! live, and keep on Enter / Save.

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
    until_making(win, |win| win.press("v"));
    win.settle_reads();
}

#[test]
fn cluster_values_switches_methods_and_outputs_and_saves() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let draft = win.making().expect("cluster-values draft");
    assert_eq!(draft.long_name, "cluster-values");
    assert_eq!(draft.on, Some(win.table()));
    assert_eq!(draft.value("column"), Some("city"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch output to `cluster key`, then switch to `levenshtein` (resets output to merge).
    win.click_text("cluster key");
    win.settle_reads();
    assert_eq!(win.making().unwrap().value("output"), Some("key"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    win.click_text("levenshtein");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("method"), Some("levenshtein"));
    assert_eq!(draft.value("output"), Some(""));
    assert_eq!(draft.value("max_distance"), Some("1"));
    assert!(!win.grid_faded(), "{:?}", win.said());

    // Switch to `soundex` (clears `max_distance`).
    win.click_text("soundex");
    win.settle_reads();
    let draft = win.making().unwrap();
    assert_eq!(draft.value("method"), Some("soundex"));
    assert_eq!(draft.value("max_distance"), Some(""));
    assert!(!win.grid_faded(), "{:?}", win.said());

    let before = win.snapshot();
    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?}", win.said());
    assert_eq!(kept[0].name, format!("{}_clustered_city", win.table()));
    assert_eq!(win.snapshot(), before);

    win.save().expect("save records cluster-values");
    assert!(
        win.manifest_steps()
            .iter()
            .any(|s| s.ends_with("_clustered_city")),
        "{:?}",
        win.manifest_steps()
    );
}

#[test]
fn cluster_values_starts_from_header_menu_and_palette_with_the_same_draft() {
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    start_with_key(&mut win, "city");
    let from_key = win.making().expect("draft from key");

    let mut win = OpWindow::on_copy_of(WITH_NULLS).with_height(1400.0);
    win.cursor_on("city");
    until_making(&mut win, |win| {
        win.header_menu("city", "Merge near-duplicate values");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("cluster-values"));
    assert_eq!(win.making(), Some(from_key));
}
