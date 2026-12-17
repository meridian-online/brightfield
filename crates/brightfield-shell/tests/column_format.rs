//! **An analyst sets a column's number format once in the inspector, and the tile, the grid and
//! the tooltip follow it.** Driven through a real window over a Protocol Brightfield made of the
//! California sample, as opening the file makes one.

use crate::support::operations::{self, OpWindow};
use brightfield_shell::column_format::{FormatChoice, DEFAULT_WORDS};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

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
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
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

/// The grid copy of the Protocol's table, whose record the format is kept in.
fn grid_copy(win: &OpWindow) -> std::path::PathBuf {
    let grid = win
        .app
        .own_protocol()
        .expect("the window holds the Protocol")
        .dir
        .join(".grid");
    std::fs::read_dir(&grid)
        .expect("the Protocol has a grid copy")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "parquet"))
        .expect("the grid copy is a Parquet file")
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

    // A column order other than the one a fresh open gives, which choosing a
    // format keeps.
    let order = brightfield_shell::app::GridSort {
        field: brightfield_shell::app::SortField::Name,
        descending: true,
    };
    assert_ne!(win.app.grid_sort(), order);
    win.app.set_grid_sort(order);
    win.settle();
    let two_places = row(&win, Some(",.2f"));
    choose(&mut win, &two_places);
    assert_eq!(
        win.app.grid_sort(),
        order,
        "the grid keeps its column order"
    );
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the inspector stays open"
    );

    let copy = grid_copy(&win);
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

/// **A format chosen while the dashboard holds unsaved edits is not kept**: showing it would open
/// the file again over those edits, so nothing is written and the column is shown as it was.
#[test]
fn a_format_chosen_over_unsaved_edits_is_not_kept() {
    let mut win = with_income();
    let before = income_shown(&win);
    win.app.chart_doc_mut().mark_draft_edited();
    win.settle();
    assert!(win.app.has_unsaved_work(), "the dashboard holds an edit");
    let current = row_in_use(&win);
    win.click_text(&current.words);
    win.settle();
    win.click_text(&row(&win, Some(",.2f")).words);
    win.settle();
    assert_eq!(
        brightfield_shell::data_file::preference_of(&grid_copy(&win), INCOME).number_format,
        None,
        "the record prefers nothing the window is not drawing"
    );
    assert_eq!(income_shown(&win), before);
    assert!(win.app.has_unsaved_work(), "the edit is still there");
    assert!(
        row_in_use(&win).format.is_none(),
        "the default is still in use"
    );
}

/// **A record changed on disk is read again when the file is**: the drop-down checks the format
/// the reopened window draws, not the one it read before.
#[test]
fn the_drop_down_follows_a_record_changed_before_a_reload() {
    let mut win = with_income();
    assert!(row(&win, None).current);
    let copy = grid_copy(&win);
    brightfield_shell::data_file::set_preference(
        &copy,
        INCOME,
        brightfield_shell::column_record::Prefer {
            number_format: Some(".3~s".into()),
            date_format: None,
        },
    )
    .expect("the record writes");
    let ctx = win.ctx.clone();
    win.app.reload_data_file(&ctx);
    win.settle();
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        row(&win, Some(".3~s")).current,
        "the record's format is checked"
    );
}

/// **The table a later step makes offers no column format**: its rows are a copy derived from the
/// step, which no lasting record is kept for.
#[test]
fn a_later_steps_table_offers_no_column_format() {
    let mut win = OpWindow::on_copy_prepared(SAMPLE, |dir| {
        let opened = brightfield_shell::data_file::open(&dir.join(SAMPLE).to_string_lossy())
            .expect("the sample opens");
        opened.protocol.save_to(dir).expect("the Protocol saves");
        brightfield_shell::operation::record(
            &operations::runner(),
            dir,
            "limit-rows",
            "california_housing_sample",
            "top",
            &[("count", "10")],
        )
        .expect("arc records top");
    });
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app.inspector_format().get().is_some(),
        "the file's own table offers a format"
    );
    win.show_grid_of("top");
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app
            .chart_doc()
            .selected_column()
            .is_some_and(|c| c.column == INCOME),
        "{INCOME} is selected"
    );
    assert_eq!(win.app.inspector_format().get(), None);
}

/// **A saved chart over a saved Protocol offers no column format**: showing one opens the file as
/// Reload does, which would put a generated dashboard in place of the saved chart.
#[test]
fn a_saved_chart_over_a_saved_protocol_offers_no_column_format() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert!(
        win.app.inspector_format().get().is_some(),
        "the generated dashboard offers a format"
    );
    win.key_with(
        egui::Key::S,
        egui::Modifiers {
            command: true,
            mac_cmd: cfg!(target_os = "macos"),
            ctrl: !cfg!(target_os = "macos"),
            ..Default::default()
        },
    );
    let spec = win.app.chart_doc().spec_path.clone();
    assert!(
        spec.as_deref()
            .and_then(|s| s.parent()?.file_name())
            .is_some_and(|f| f == "dashboards"),
        "the Save wrote the chart under dashboards/: {spec:?}"
    );
    win.app.chart_doc_mut().select_column(INCOME);
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    assert_eq!(win.app.inspector_format().get(), None);
}

/// **A lone file's inspector stays open once a format is chosen**: the file's own Protocol is one
/// step, whose rails a new document would open shut.
#[test]
fn a_lone_files_inspector_stays_open_once_a_format_is_chosen() {
    let mut win = OpWindow::on_copy_of(SAMPLE);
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
    win.app
        .set_right_rail_tab(brightfield_shell::window::RightRailTab::Inspector);
    win.settle();
    let two_places = row(&win, Some(",.2f"));
    choose(&mut win, &two_places);
    assert!(
        !win.app.rail_is_collapsed(INSPECTOR_RAIL),
        "the inspector stays open"
    );
    assert_eq!(income_shown(&win).cell_format.as_deref(), Some(",.2f"));
}

/// A trusted saved Protocol over `site_readings_sample.csv` in a temp folder of its own, ready to
/// open on a worker.
fn saved_site_readings_protocol() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("bf-format-other-")
        .tempdir()
        .expect("a temp folder for the other Protocol");
    let csv = dir.path().join("site_readings_sample.csv");
    std::fs::copy(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/site_readings_sample.csv"),
        &csv,
    )
    .expect("the fixture copies");
    let opened = brightfield_shell::data_file::open(&csv.to_string_lossy())
        .expect("the second fixture opens");
    opened
        .protocol
        .save_to(dir.path())
        .expect("the second Protocol saves");
    brightfield_shell::trust::Store::current()
        .trust(dir.path())
        .expect("the second Protocol is trusted");
    dir
}

/// Drive `win` until `done` holds, or fail saying `what`.
fn step_until(win: &mut OpWindow, what: &str, done: impl Fn(&OpWindow) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !done(win) {
        assert!(
            std::time::Instant::now() < deadline,
            "{what}; banners: {}",
            win.banners()
        );
        win.run(Vec::new());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// **Choosing a column format while another Protocol is opening on a worker is refused and keeps
/// that open**: the inspector stays clickable while the worker reads, and taking a format there
/// must neither write the record nor drop the in-flight open.
#[test]
fn a_format_chosen_while_a_protocol_opens_on_a_worker_is_refused_and_keeps_the_open() {
    let mut win = with_income();
    let other = saved_site_readings_protocol();
    let copy = grid_copy(&win);
    let before = income_shown(&win);

    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            other.path().join("arcform.yaml"),
        ));
    step_until(&mut win, "the second Protocol is read on its worker", |w| {
        w.app.worker_open_read()
    });
    assert!(
        win.app.opening_protocol().is_some(),
        "the second Protocol is still opening on its worker"
    );

    let toasts = win.app.toasts().len();
    let current = row_in_use(&win);
    win.click_text(&current.words);
    win.click_text(&row(&win, Some(",.2f")).words);

    assert!(
        win.app.opening_protocol().is_some(),
        "choosing a format did not drop the Protocol opening on a worker"
    );
    assert!(
        win.app.toasts().len() > toasts,
        "a warning toast said why the format was not taken"
    );
    assert!(
        win.texts
            .iter()
            .any(|t| t.contains("once the window has finished what it is doing")),
        "the settled-window notice was drawn: {:?}",
        win.texts
    );
    assert_eq!(
        brightfield_shell::data_file::preference_of(&copy, INCOME).number_format,
        None,
        "nothing was written to the record"
    );
    assert_eq!(income_shown(&win), before);

    win.app.hold_worker_opens(false);
    step_until(&mut win, "the second Protocol lands", |w| {
        w.app.opening_protocol().is_none()
            && w.app
                .chart_doc()
                .tile_columns()
                .iter()
                .any(|c| c.column == "reading")
    });
}

/// **Choosing a column format while a worker's landed open waits on the close question is refused
/// with the settled-window notice and keeps the landed open.**
#[test]
fn a_format_chosen_while_a_landed_open_waits_on_the_close_question_keeps_the_open() {
    let mut win = with_income();
    let other = saved_site_readings_protocol();
    let copy = grid_copy(&win);
    let two_places = row(&win, Some(",.2f"));

    win.app.set_opening_protocols_on_a_worker(true);
    win.app.hold_worker_opens(true);
    win.app
        .open_queue()
        .push(brightfield_shell::open_queue::OpenRequest::Path(
            other.path().join("arcform.yaml"),
        ));
    step_until(&mut win, "the second Protocol is read on its worker", |w| {
        w.app.worker_open_read()
    });
    win.app.chart_doc_mut().mark_draft_edited();
    win.app.hold_worker_opens(false);
    step_until(
        &mut win,
        "the landed open waits on the close question",
        |w| w.app.landed_open().is_some(),
    );

    let toasts = win.app.toasts().len();
    win.app.inspector_format().choose(INCOME, &two_places);
    win.run(Vec::new());

    assert!(
        win.app.landed_open().is_some(),
        "choosing a format did not drop the landed open"
    );
    assert!(
        win.app.toasts().len() > toasts,
        "a warning toast said why the format was not taken"
    );
    assert!(
        win.texts
            .iter()
            .any(|t| t.contains("once the window has finished what it is doing")),
        "the settled-window notice was drawn: {:?}",
        win.texts
    );
    assert_eq!(
        brightfield_shell::data_file::preference_of(&copy, INCOME).number_format,
        None,
        "nothing was written to the record"
    );

    // This window keeps no versions, so the first answer says the draft cannot be kept, and the
    // second closes with nothing kept so the landed Protocol takes the window.
    win.click_text("Close without saving");
    win.click_text("Close without saving");
    step_until(&mut win, "the landed Protocol opens once agreed", |w| {
        w.app.landed_open().is_none()
            && w.app
                .chart_doc()
                .tile_columns()
                .iter()
                .any(|c| c.column == "reading")
    });
}
