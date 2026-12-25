//! **⌘V reads a table from the clipboard**, shows it, and adds it to the
//! Protocol as a file of its own, by the key and by the command a click chooses.

use std::path::PathBuf;

use crate::support::scenes;

const TABLE: &str = "id\tregion\n1\tNorth\n2\t\"South, far\"\n";

fn folder(win: &scenes::Window) -> PathBuf {
    win.app.held_protocol_dir().expect("a Protocol's folder")
}

fn sources(win: &scenes::Window) -> usize {
    win.app
        .own_protocol()
        .or_else(|| win.app.model_pane().map(|m| &m.protocol))
        .map_or(0, |p| p.sources.tables.len())
}

/// Hand the window `text` as the platform hands it a paste.
fn paste(win: &mut scenes::Window, text: &str) {
    win.run(vec![vec![egui::Event::Paste(text.to_owned())]]);
    win.settle();
}

/// Run frames until the add has landed.
fn landed(win: &mut scenes::Window, before: usize) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while sources(win) == before {
        assert!(
            std::time::Instant::now() < until,
            "no source was added: {}",
            win.said()
        );
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_paste_is_shown_first_and_added_as_a_file_and_a_source() {
    let mut win = scenes::data_file();
    let (dir, before) = (folder(&win), sources(&win));
    paste(&mut win, TABLE);
    assert_eq!(win.app.open_overlay(), Some("paste-table"));
    let shown = win.app.pasted_table().expect("the sheet's table");
    assert_eq!(shown.columns(), ["id", "region"]);
    assert_eq!(shown.rows().len(), 2);
    assert!(
        !dir.join("pasted.csv").exists(),
        "written before the answer"
    );

    win.key(egui::Key::Enter);
    landed(&mut win, before);
    let written = std::fs::read_to_string(dir.join("pasted.csv")).expect("the pasted file");
    assert_eq!(written, "id,region\n1,North\n2,\"South, far\"\n");
}

#[test]
fn the_command_asks_the_platform_for_the_clipboard_and_shows_what_comes() {
    let mut win = scenes::data_file();
    win.viewport_commands.clear();
    win.app.open_queue().ask_verb("paste-table");
    win.run(vec![Vec::new()]);
    assert!(
        win.viewport_commands
            .contains(&egui::ViewportCommand::RequestPaste),
        "a click did not ask for the clipboard"
    );
    paste(&mut win, TABLE);
    assert_eq!(win.app.open_overlay(), Some("paste-table"));
}

#[test]
fn cancelling_or_pasting_no_table_writes_nothing() {
    let mut win = scenes::data_file();
    let (dir, before) = (folder(&win), sources(&win));
    paste(&mut win, TABLE);
    win.key(egui::Key::Escape);
    win.settle();
    assert_eq!(win.app.open_overlay(), None);
    paste(&mut win, "just a sentence");
    assert_eq!(
        win.app.open_overlay(),
        None,
        "a sentence was taken as a table"
    );
    assert_eq!(sources(&win), before);
    assert!(!dir.join("pasted.csv").exists());
}

#[test]
fn a_second_paste_of_one_name_keeps_the_first_file() {
    let mut win = scenes::data_file();
    let (dir, before) = (folder(&win), sources(&win));
    paste(&mut win, TABLE);
    win.key(egui::Key::Enter);
    landed(&mut win, before);
    let first = std::fs::read(dir.join("pasted.csv")).unwrap();
    let before = sources(&win);
    paste(&mut win, "id\tregion\n9\tWest\n");
    win.key(egui::Key::Enter);
    landed(&mut win, before);
    assert_eq!(std::fs::read(dir.join("pasted.csv")).unwrap(), first);
    assert!(dir.join("pasted_2.csv").is_file());
}

/// The app adds on a worker: the file it wrote for the paste is deleted there
/// when the add fails, and kept when it lands.
#[test]
fn a_paste_added_on_a_worker_leaves_no_file_when_it_fails() {
    let mut win = scenes::data_file();
    let (dir, before) = (folder(&win), sources(&win));
    win.app.set_opening_protocols_on_a_worker(true);
    win.app
        .set_runner(Some(brightfield_shell::run::Runner::at("/usr/bin/false")));
    paste(&mut win, TABLE);
    win.key(egui::Key::Enter);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while win.app.open_overlay().is_some() {
        assert!(std::time::Instant::now() < until, "the add did not end");
        win.settle();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        win.said().contains("Could not open"),
        "no refusal: {}",
        win.said()
    );
    assert_eq!(sources(&win), before);
    assert!(!dir.join("pasted.csv").exists(), "{}", win.said());

    win.app
        .set_runner(Some(brightfield_shell::run::Runner::at(env!(
            "CARGO_BIN_EXE_brightfield-shell"
        ))));
    paste(&mut win, TABLE);
    win.key(egui::Key::Enter);
    landed(&mut win, before);
    assert!(dir.join("pasted.csv").is_file(), "{}", win.said());
}
