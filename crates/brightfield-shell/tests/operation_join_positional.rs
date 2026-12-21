//! `join-positional` in the window: combine two tables side by side by row
//! position, with optional ordering and column prefix. `p` on a cell, "Put
//! tables side by side" on a header's menu, or the palette opens the spine's
//! pick; Enter on a table opens the form with live preview, and Enter keeps the
//! step (`<table>_beside_<other>`).

use crate::support::operations;

use std::path::Path;
use std::time::{Duration, Instant};

use brightfield_shell::data_file;
use brightfield_shell::operation::{self, StepRequest};
use brightfield_shell::operation_ui::join_positional::{ORDER_BY_FIELD, PREFIX_FIELD};
use operations::{runner, OpWindow};

const SAMPLE: &str = "california_housing_sample.csv";
const ROOT: &str = "california_housing_sample";

/// Save the sample's Protocol into `dir` and record `by_age` on the loaded table.
fn by_age(dir: &Path) {
    let opened = data_file::open(&dir.join(SAMPLE).to_string_lossy()).expect("the sample opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    let request = StepRequest {
        long_name: "summarise-rows".to_string(),
        on: Some(ROOT.to_string()),
        reads: Vec::new(),
        args: vec![
            ("aggregates".to_string(), "count(*) AS n".to_string()),
            ("group_by".to_string(), "house_age".to_string()),
        ],
    };
    operation::record_step(&runner(), dir, "by_age", &request)
        .unwrap_or_else(|e| panic!("arc records by_age: {e}"));
}

fn window() -> OpWindow {
    OpWindow::on_copy_prepared(SAMPLE, by_age)
}

fn reading_description(win: &OpWindow) -> bool {
    win.app
        .operation_said()
        .is_some_and(|said| said.starts_with("Reading arc's description"))
}

fn until_picking(win: &mut OpWindow, mut start: impl FnMut(&mut OpWindow)) {
    for _ in 0..600 {
        start(win);
        if win.app.spine_pick().is_some() {
            let deadline = Instant::now() + Duration::from_secs(60);
            while win
                .app
                .spine_pick()
                .is_some_and(|pick| pick.candidates().iter().any(|c| c.columns.is_none()))
            {
                assert!(Instant::now() < deadline, "the columns never arrived");
                std::thread::sleep(Duration::from_millis(5));
                win.run(Vec::new());
            }
            win.settle();
            return;
        }
        assert!(reading_description(win), "{:?}", win.said());
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    panic!("arc's description never came");
}

fn take(win: &mut OpWindow, table: &str) {
    let under = win
        .app
        .spine_pick()
        .and_then(|pick| pick.under_cursor())
        .map(|c| c.table.clone());
    assert_eq!(under.as_deref(), Some(table));
    win.key(egui::Key::Enter);
    assert!(win.making().is_some(), "{:?}", win.said());
    win.settle_reads();
    win.wait_for_preview();
}

fn start_with_key(win: &mut OpWindow, column: &str) {
    win.cursor_on(column);
    until_picking(win, |win| win.press("p"));
    take(win, "by_age");
}

fn retype(win: &mut OpWindow, id: &str, text: &str) {
    let rect = win
        .ctx
        .read_response(egui::Id::new(id))
        .unwrap_or_else(|| panic!("the form drew no field {id}"))
        .rect;
    win.click(rect.center());
    win.key_with(egui::Key::A, egui::Modifiers::COMMAND);
    win.type_text(text);
    win.settle_reads();
}

#[test]
fn join_positional_previews_live_and_updates_on_prefix_and_order_by() {
    let mut win = window();
    start_with_key(&mut win, "house_age");
    let draft = win.making().expect("join-positional draft");
    assert_eq!(draft.long_name, "join-positional");
    assert_eq!(draft.on.as_deref(), Some(ROOT));
    assert_eq!(draft.reads, [("other".to_string(), "by_age".to_string())]);
    assert!(!win.grid_faded(), "{:?}", win.said());
    let columns = win.grid_columns();
    assert!(columns.contains(&"by_age_n".to_string()), "{columns:?}");
    let editor = win.editor_text();
    assert!(editor.contains("POSITIONAL JOIN"), "{editor}");

    retype(&mut win, PREFIX_FIELD, "side_");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.grid_columns().contains(&"side_n".to_string()),
        "{:?}",
        win.grid_columns()
    );

    retype(&mut win, ORDER_BY_FIELD, "house_age desc");
    assert!(!win.grid_faded(), "{:?}", win.said());
    assert!(
        win.editor_text().contains("ORDER BY house_age desc"),
        "{}",
        win.editor_text()
    );
}

#[test]
fn join_positional_keeps_saves_and_reopens_with_same_preview_columns() {
    let mut win = window();
    start_with_key(&mut win, "house_age");
    let columns = win.grid_columns();
    let before = win.snapshot();

    win.key(egui::Key::Enter);
    let kept = win.kept();
    assert_eq!(kept.len(), 1, "{:?} {}", win.said(), win.banners());
    let name = format!("{ROOT}_beside_by_age");
    assert_eq!(kept[0].name, name);
    assert!(
        kept[0].statement.contains("POSITIONAL JOIN"),
        "{}",
        kept[0].statement
    );
    assert!(win.making().is_none());
    assert_eq!(win.snapshot(), before);

    let statement = kept[0].statement.clone();
    win.save()
        .unwrap_or_else(|e| panic!("the Save records: {e}"));
    assert!(win.manifest_steps().contains(&name));
    assert_eq!(win.model_of(&name), statement);

    let mut again = win.reopen();
    assert!(!again.step_ran(&name));
    again.show_grid_of(&name);
    assert_eq!(again.preview_columns(), columns);
}

#[test]
fn join_positional_starts_from_header_menu_and_palette_with_same_draft() {
    let mut win = window();
    start_with_key(&mut win, "house_age");
    let from_key = win.making().expect("draft from key");

    let mut win = window().with_height(1600.0);
    win.cursor_on("house_age");
    until_picking(&mut win, |win| {
        win.header_menu("house_age", "Put tables side by side");
        win.settle();
    });
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key.clone()));

    let mut win = window();
    win.cursor_on("house_age");
    until_picking(&mut win, |win| win.palette("join-positional"));
    take(&mut win, "by_age");
    assert_eq!(win.making(), Some(from_key));
}

#[test]
fn join_positional_with_no_other_table_says_what_it_needs() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.cursor_on("house_age");
    for _ in 0..600 {
        win.press("p");
        if !reading_description(&win) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        win.run(Vec::new());
    }
    assert!(win.app.spine_pick().is_none());
    assert!(win.making().is_none());
    assert_eq!(
        win.said().as_deref(),
        Some("Put tables side by side needs a second table in the Protocol. Add one first.")
    );
}
