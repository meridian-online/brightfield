//! **The Share button and its menu**: the button stands beside Run, its key
//! opens the same menu, the menu lists the selected node's section and then the
//! Protocol's, a row performs its verb, and Escape puts the menu away.

use crate::support::scenes;

use crate::support::agent_protocol;

use brightfield_protocol::layout::Flow;
use brightfield_shell::share_menu::{OPEN_A_TILE, SHARE};
use brightfield_shell::window::Boot;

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
    win.press("cmd-alt-c");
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
    // The rows that write a file name its format; the early-access rows keep
    // their own words.
    assert!(drew(&win, "Hosted protocols \u{2197}"));
    assert_labels_fit_their_rows(
        &win,
        &["Export chart as PNG\u{2026}", "Save a copy (.zip)\u{2026}"],
    );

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
    assert!(drew(&win, "Send it on a schedule \u{2197}"));
    assert_labels_fit_their_rows(
        &win,
        &[
            "Save rows as Excel (.xlsx)\u{2026}",
            "Save rows as CSV (.csv)\u{2026}",
        ],
    );
}

/// Each row's label is drawn on one line inside its row: the menu is as wide
/// as its widest label, so a format named on a row does not wrap or spill.
fn assert_labels_fit_their_rows(win: &scenes::Window, labels: &[&str]) {
    let rows = win.app.share_menu_rows();
    let height = rows[0].1.height();
    for (longname, row) in rows {
        assert!(
            (row.height() - height).abs() < 0.5,
            "{longname}'s row {row:?} is not one line high"
        );
    }
    for label in labels {
        let (at, _) = win
            .drawn
            .iter()
            .find(|(_, said)| said == label)
            .unwrap_or_else(|| panic!("the menu drew no {label:?}"));
        let (longname, row) = rows
            .iter()
            .find(|(_, row)| row.contains(at.center()))
            .unwrap_or_else(|| panic!("{label:?} at {at:?} is in no row of the menu"));
        assert!(
            row.contains_rect(*at),
            "{longname}'s label {label:?} at {at:?} spills out of its row {row:?}"
        );
    }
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
fn the_panel_grid_greys_the_picture_rows_until_a_tile_is_open() {
    // An agent-written Protocol opens as its panels' tiles, with no tile open.
    let ran = agent_protocol::ran_fixture("co2-per-capita");
    let manifest = ran.dir.join("arcform.yaml");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .expect("the CO2 Protocol opens");
    let mut win = scenes::Window::open(boot);
    win.settle();
    assert!(
        win.app
            .panel_tiles()
            .is_some_and(|tiles| tiles.selected().is_none()),
        "the Protocol did not open on its panel grid"
    );

    win.press("cmd-alt-s");
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    assert_eq!(
        rows(&win)[..3],
        [
            "copy-chart-picture",
            "export-chart-picture",
            "early-access-publish"
        ]
    );
    assert_eq!(
        win.app
            .availability_of("copy-chart-picture")
            .map(|a| a.is_available()),
        Some(false)
    );
    // Unavailable picture rows state their reason inline immediately when the menu opens,
    // without requiring hover or keyboard movement first.
    assert!(
        drew(&win, OPEN_A_TILE),
        "the greyed picture row did not state inline how to reach a picture on open"
    );
}

#[test]
fn unavailable_export_rows_state_their_reason_inline_in_the_share_menu() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(dir.path().join("data")).expect("data dir");
    std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
    std::fs::write(dir.path().join("data/sales.csv"), "region,amount\nN,10\n").expect("csv");
    std::fs::write(
        dir.path().join("models/sales.sql"),
        "CREATE OR REPLACE TABLE sales AS SELECT * FROM read_csv('data/sales.csv');\n",
    )
    .expect("sql");
    let manifest = dir.path().join("arcform.yaml");
    std::fs::write(
        &manifest,
        "name: unrun_sales\nengine: duckdb\nsteps:\n  - name: sales\n    sql: models/sales.sql\n",
    )
    .expect("manifest");
    brightfield_shell::trust::Store::current()
        .trust(dir.path())
        .expect("trust protocol");
    let boot = Boot::open(manifest.to_str().expect("utf-8"), Flow::Vertical, None)
        .expect("protocol opens");
    let mut win = scenes::Window::open(boot);
    win.settle();
    // Open the unrun table's Grid, then open the Share menu.
    win.choose("quick-open");
    win.key(egui::Key::Enter);
    win.settle();
    win.press("cmd-alt-g");
    win.settle();
    win.press("cmd-alt-s");
    assert_eq!(win.app.open_overlay(), Some("share-menu"));
    assert_eq!(
        rows(&win)[..2],
        ["save-rows-excel", "save-rows-csv"],
        "table selection offers Excel and CSV export rows"
    );
    assert_eq!(
        win.app
            .availability_of("save-rows-excel")
            .map(|a| a.is_available()),
        Some(false)
    );
    assert!(
        drew(&win, "Run the Protocol to save its rows."),
        "unavailable export rows did not explain inline why they are disabled; drew: {:?}",
        win.drawn.iter().map(|(_, s)| s).collect::<Vec<_>>()
    );
}

#[test]
fn the_front_door_has_no_share_button() {
    let mut win = scenes::door();
    win.settle();
    assert_eq!(win.app.share_control_rect(), None);
}
