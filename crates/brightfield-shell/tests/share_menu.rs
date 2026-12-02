//! **The Share button and its menu**: the button stands beside Run, its key
//! opens the same menu, the menu lists the selected node's section and then the
//! Protocol's, a row performs its verb, and Escape puts the menu away.

#[path = "support/scenes.rs"]
mod scenes;

use brightfield_shell::share_menu::SHARE;

/// The verbs the open menu drew, top to bottom.
fn rows(win: &scenes::Window) -> Vec<&'static str> {
    win.app
        .share_menu_rows()
        .iter()
        .map(|(longname, _)| *longname)
        .collect()
}

/// Whether the last frame drew `text` anywhere.
fn drew(win: &scenes::Window, text: &str) -> bool {
    win.drawn.iter().any(|(_, said)| said == text)
}

#[test]
fn the_share_button_opens_the_menu_below_it() {
    let mut win = scenes::data_file();
    win.settle();
    let share = win
        .app
        .share_control_rect()
        .expect("the title band drew no Share button");
    let run = win
        .app
        .run_control_rect()
        .expect("the title band drew no Run control");
    assert!(
        share.right() <= run.left(),
        "Share {share:?} is not left of Run {run:?}"
    );
    assert!(
        (share.center().y - run.center().y).abs() < 1.0,
        "Share and Run do not stand on one line"
    );

    win.click(share.center());
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    let drawn = win.app.share_menu_rows();
    assert!(!drawn.is_empty(), "the menu drew no rows");
    for (longname, rect) in drawn {
        assert!(
            rect.top() >= share.bottom(),
            "{longname} at {rect:?} is not below the Share button {share:?}"
        );
    }
    // The data file's dashboard is a chart: its picture, then the Protocol.
    assert_eq!(
        rows(&win),
        [
            "copy-chart-picture",
            "export-chart-picture",
            "early-access-publish",
            "share-protocol",
            "early-access-collaborate",
        ]
    );
    assert!(drew(&win, "Save a copy to share\u{2026}"));
    assert!(drew(&win, "Hosted protocols \u{2197}"));

    // The button closes the menu it opened.
    win.click(share.center());
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.share_menu_rows().is_empty());
}

#[test]
fn the_share_key_opens_the_menu() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-s");
    assert_eq!(win.answered, [SHARE]);
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
}

#[test]
fn a_table_shares_its_rows_then_the_protocol() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-g");
    win.press("cmd-alt-s");
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    assert_eq!(
        rows(&win),
        [
            "save-rows-excel",
            "save-rows-csv",
            "early-access-schedule",
            "share-protocol",
            "early-access-collaborate",
        ]
    );
}

#[test]
fn a_menu_row_performs_its_verb() {
    let mut win = scenes::live_chart("scatter.yaml");
    win.press("cmd-alt-s");
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    let (longname, copy) = win.app.share_menu_rows()[0];
    assert_eq!(longname, "copy-chart-picture");
    win.commands.clear();
    win.click(copy.center());

    assert_eq!(win.app.open_overlay(), None, "taking a row closes the menu");
    let copied = win.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyImage(image) => Some(image.size),
        _ => None,
    });
    let size = copied.expect("Copy picture put no picture on the clipboard");
    assert!(size[0] > 0 && size[1] > 0, "the copied picture is empty");
    assert!(
        drew(&win, "Copied the chart as a picture"),
        "no toast said the picture was copied"
    );
}

#[test]
fn enter_takes_the_row_under_the_keys_cursor() {
    let mut win = scenes::live_chart("scatter.yaml");
    win.press("cmd-alt-s");
    // Down twice from Copy picture: Keep it published, which opens the door.
    win.key(egui::Key::ArrowDown);
    win.key(egui::Key::ArrowDown);
    win.commands.clear();
    win.key(egui::Key::Enter);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    let opened: Vec<String> = win
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        [brightfield_shell::share_door::door_url(
            brightfield_shell::share_door::Want::Publish
        )]
    );
}

#[test]
fn escape_closes_the_menu() {
    let mut win = scenes::data_file();
    win.press("cmd-alt-s");
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    assert!(win.app.share_menu_rows().is_empty());
}

#[test]
fn the_front_door_has_no_share_button() {
    let mut win = scenes::door();
    win.settle();
    assert_eq!(win.app.share_control_rect(), None);
}
