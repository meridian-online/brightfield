//! **An analyst sets a column's number format once in the inspector, and the tile, the grid and
//! the tooltip follow it.** Driven through a real window over a Protocol Brightfield made of the
//! California sample, as opening the file makes one.

#[path = "support/operations.rs"]
mod operations;

use brightfield_shell::column_format::{FormatChoice, DEFAULT_WORDS};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;
use operations::OpWindow;

const SAMPLE: &str = "california_housing_sample.csv";
/// A number column of the sample that has a tile of its own.
const INCOME: &str = "median_income";

/// The sample's own Protocol in a window, its inspector rail open and `INCOME` selected.
fn with_income() -> OpWindow {
    let mut win = OpWindow::on_own_protocol(SAMPLE);
    if win.app.rail_is_collapsed(INSPECTOR_RAIL) {
        win.key_with(
            egui::Key::B,
            egui::Modifiers {
                alt: true,
                command: true,
                mac_cmd: cfg!(target_os = "macos"),
                ctrl: !cfg!(target_os = "macos"),
                ..Default::default()
            },
        );
    }
    win.app.chart_doc_mut().select_column(INCOME);
    win.settle();
    win
}

/// The row of the format drop-down the window offers for `INCOME` that records `format`.
fn row(win: &OpWindow, format: Option<&str>) -> FormatChoice {
    let offer = win
        .app
        .inspector_format()
        .get()
        .expect("a number column is offered a format drop-down");
    assert_eq!(offer.column, INCOME);
    offer
        .choices
        .into_iter()
        .find(|c| c.format.as_deref() == format)
        .unwrap_or_else(|| panic!("no row records {format:?}"))
}

/// What the dashboard says of `INCOME` now: the grid prints its cells, and the tooltip its
/// values, by this representation, and its tile writes the tick format.
fn income_shown(win: &OpWindow) -> brightfield_shell::representation::Representation {
    win.app
        .chart_doc()
        .tile_columns()
        .iter()
        .find(|c| c.column == INCOME)
        .expect("the dashboard has a tile of median_income")
        .representation
        .clone()
}

/// Choose `choice` as the analyst does: a click on the format drop-down, which shows the row in
/// use, then on `choice`'s row in the list it opens. The window keeps it and reads the file again.
fn choose(win: &mut OpWindow, choice: &FormatChoice) {
    let current = row_in_use(win);
    win.click_text(&current.words);
    win.settle();
    win.click_text(&choice.words);
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .selected_column()
            .is_some_and(|c| c.column == INCOME),
        "the column is still selected once the file is read again"
    );
}

/// The row of the format drop-down that is in use.
fn row_in_use(win: &OpWindow) -> FormatChoice {
    win.app
        .inspector_format()
        .get()
        .expect("a number column is offered a format drop-down")
        .choices
        .into_iter()
        .find(|c| c.current)
        .expect("one row is in use")
}

#[test]
fn a_chosen_format_is_kept_and_every_surface_follows_it_until_the_default_is_chosen_again() {
    let mut win = with_income();
    let default = row(&win, None);
    assert!(default.current, "nothing is preferred yet");
    assert_eq!(default.words, DEFAULT_WORDS);
    assert!(
        win.texts.iter().any(|t| t == &default.words),
        "the Column section drew its format drop-down: {:?}",
        win.texts
    );
    let before = income_shown(&win);
    assert_ne!(before.cell_format.as_deref(), Some(",.2f"));

    let two_places = row(&win, Some(",.2f"));
    choose(&mut win, &two_places);

    let grid = win
        .app
        .own_protocol()
        .expect("the window still holds the Protocol")
        .dir
        .join(".grid");
    let copy = std::fs::read_dir(&grid)
        .expect("the Protocol has a grid copy")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "parquet"))
        .expect("the grid copy is a Parquet file");
    assert_eq!(
        brightfield_shell::data_file::preference_of(&copy, INCOME)
            .number_format
            .as_deref(),
        Some(",.2f"),
        "the record keeps the preference"
    );
    let shown = income_shown(&win);
    assert_eq!(
        shown.cell_format.as_deref(),
        Some(",.2f"),
        "the grid follows"
    );
    assert_eq!(
        shown.compact_format.as_deref(),
        Some(",.2f"),
        "the tooltip follows"
    );
    assert_eq!(
        shown.tick_format.as_deref(),
        Some(",.2f"),
        "the tile's axis follows"
    );
    let spec = win.editor_text();
    assert!(
        spec.contains(",.2f"),
        "the generated dashboard writes the tick format:\n{spec}"
    );
    assert!(row(&win, Some(",.2f")).current, "the row chosen is checked");

    let default = row(&win, None);
    choose(&mut win, &default);
    assert_eq!(
        brightfield_shell::data_file::preference_of(&copy, INCOME).number_format,
        None,
        "the default clears the preference"
    );
    assert_eq!(income_shown(&win), before, "the column is shown as before");
}
