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

    // Exercise the scrollable header context menu at the default 900pt viewport
    // by opening the menu, scrolling to the bottom item, and clicking it.
    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    let mut passes = 0;
    until_making(&mut win, |win| {
        passes += 1;
        win.header(
            "city",
            brightfield_shell::operation_ui::HeaderPart::Menu,
            brightfield_shell::operation_ui::header::Gesture::Secondary,
        );
        // The first opening shows the menu's first row. A retry, while arc's
        // description is still being read, opens the menu again where the
        // last pass left its scroll, at the bottom, and only a retry may.
        let menu_pos = win
            .text_rects
            .iter()
            .find(|(text, _)| text.contains("Hide a column"))
            .map(|(_, rect)| rect.center());
        let scrolled = win
            .text_rects
            .iter()
            .any(|(text, _)| text.contains("Merge near-duplicate values"));
        if passes == 1 {
            assert!(
                menu_pos.is_some(),
                "the header menu's first opening did not show its first row"
            );
        } else {
            assert!(
                menu_pos.is_some() || scrolled,
                "the header menu opened again with neither its first row nor its last"
            );
        }
        if let Some(menu_pos) = menu_pos {
            win.run(vec![egui::Event::PointerMoved(menu_pos)]);
            win.run(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -600.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]);
        }
        win.settle();
        let bottom_rect = win
            .text_rects
            .iter()
            .find(|(text, _)| text.contains("Merge near-duplicate values"))
            .map(|(_, rect)| *rect)
            .expect("scrolled menu shows Merge near-duplicate values");
        assert!(
            bottom_rect.bottom() <= 900.0,
            "scrolled bottom header-menu item must sit within the 900pt viewport: {bottom_rect:?}"
        );
        win.click_text("Merge near-duplicate values");
    });
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = OpWindow::on_copy_of(WITH_NULLS);
    win.cursor_on("city");
    until_making(&mut win, |win| win.palette("cluster-values"));
    assert_eq!(win.making(), Some(from_key));
}
