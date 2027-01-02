//! The column explorer's filter: a click on a value row and a drag across a
//! histogram narrow the grid and every other column, a filtered column keeps
//! its other values on screen, and `Keep as filter` makes the filter the
//! grid's `where`.
//!
//! The table is `explorer_crossfilter.csv`: a hundred airports, 21 of them
//! with `\N` for an IATA code, all of those in Papua New Guinea or Canada and
//! above 1,500 feet, where no other airport is above 800.

use std::collections::BTreeSet;

use crate::support::operations::OpWindow;
use crate::support::scenes::{self, Window};

use brightfield_shell::column_explorer::{
    CardParts, CategoryRowDrawn, CategoryValue, CLEAR_FILTER_LABEL, KEEP_FILTER_LABEL,
};
use brightfield_shell::explorer_filter::{ExplorerFilterState, RUN_TO_BRUSH};
use brightfield_shell::window::MeridianApp;
use brightfield_shell::window::{RightRailTab, FILTER_READING, UNRUN_NOTICE, WHOLE_TABLE_NOTICE};

/// The fixture's rows, and those whose IATA code is `\N`.
const ROWS: usize = 100;
const NO_CODE: usize = 21;

/// The fixture's grid on the canvas with the rail on Columns.
fn airports(stem: &str) -> Window {
    let mut win = scenes::data_file_of(stem, "explorer_crossfilter.csv");
    if win.app.canvas_holds().view() != Some(brightfield_shell::protocol::NodeView::Grid) {
        win.press("cmd-alt-g");
    }
    win.app.set_right_rail_tab(RightRailTab::Columns);
    win.settle();
    assert_eq!(
        win.app.chart_doc().explorer_filter_refusal(),
        None,
        "the opened table's rows take a filter"
    );
    win
}

/// Frames until the rows the filter keeps have been profiled, or refused.
fn await_rows(win: &mut Window) {
    win.settle();
    let started = std::time::Instant::now();
    while win.app.grid_rows_profile_under_way()
        || win.app.column_explorer_said() == Some(FILTER_READING)
    {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "the rows the filter keeps were never read"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(vec![Vec::new()]);
    }
    win.settle();
}

/// Open or close `column`'s card by a click on its row's name.
fn toggle_card(win: &mut Window, column: &str) {
    let at = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .rows
        .iter()
        .find(|row| row.column == column)
        .unwrap_or_else(|| panic!("no row for {column}"))
        .name_rect
        .center();
    win.click(at);
}

/// The value rows `column`'s open card drew on the last frame.
fn value_rows(app: &MeridianApp, column: &str) -> Vec<CategoryRowDrawn> {
    let drawn = app.column_explorer_drawn().expect("the explorer drew");
    let card = drawn
        .cards
        .iter()
        .find(|card| card.column == column)
        .unwrap_or_else(|| panic!("no open card for {column}"));
    match &card.parts {
        CardParts::Categorical(rows) => rows.clone(),
        other => panic!("{column}'s card is not categorical: {other:?}"),
    }
}

/// What `column`'s open card counts, row by row, apart from where it drew:
/// each value, its rows and whether it is chosen.
fn figures(app: &MeridianApp, column: &str) -> Vec<(CategoryValue, u64, bool)> {
    value_rows(app, column)
        .into_iter()
        .map(|row| (row.value, row.count, row.selected))
        .collect()
}

/// The row of `column`'s card that counts `value`.
fn value_row(app: &MeridianApp, column: &str, value: &str) -> CategoryRowDrawn {
    value_rows(app, column)
        .into_iter()
        .find(|row| row.value == CategoryValue::Value(value.to_owned()))
        .unwrap_or_else(|| panic!("{column}'s card lists no {value:?}"))
}

/// Click `value`'s row in `column`'s open card, and wait for the rows the
/// filter then keeps.
fn click_value(win: &mut Window, column: &str, value: &str) {
    let at = value_row(&win.app, column, value).rect.center();
    win.click(at);
    await_rows(win);
}

/// How many rows the grid drew its count for.
fn grid_rows(win: &Window) -> usize {
    usize::try_from(
        win.app
            .chart_doc()
            .grid_drawn()
            .expect("the grid drew")
            .rows,
    )
    .expect("a row count")
}

/// The centre of the explorer's control named `name`.
fn control_at(win: &Window, name: &str) -> egui::Pos2 {
    win.app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .controls
        .iter()
        .find(|control| control.name == name)
        .unwrap_or_else(|| panic!("the explorer named no control {name:?}"))
        .rect
        .center()
}

/// How many rows of `table` on `conn` the condition keeps.
fn count(conn: &duckdb::Connection, condition: &str) -> i64 {
    conn.query_row(
        &format!("SELECT count(*) FROM t WHERE {condition}"),
        [],
        |row| row.get(0),
    )
    .unwrap_or_else(|e| panic!("DuckDB refused {condition:?}: {e}"))
}

/// **A value with a backslash, a quote, an empty value, the letters
/// `NULL`, and SQL NULL each become a condition DuckDB runs and that keeps
/// that value's rows alone.**
#[test]
fn sql_quoting_handles_backslashes_single_quotes_empty_and_null() {
    let conn = duckdb::Connection::open_in_memory().expect("an in-memory database");
    conn.execute_batch(
        "CREATE TABLE t (\"co\"\"de\" VARCHAR);
         INSERT INTO t VALUES ('\\N'), ('\\N'), ('O''Hare'), (''), ('NULL'), (NULL), (NULL),
                              (NULL), ('LHR');",
    )
    .expect("the table is made");
    let clause = |values: &[Option<&str>]| {
        let set: BTreeSet<Option<String>> = values.iter().map(|v| v.map(str::to_owned)).collect();
        ExplorerFilterState::format_equality_clause("co\"de", &set)
    };
    assert_eq!(count(&conn, &clause(&[Some("\\N")])), 2);
    assert_eq!(count(&conn, &clause(&[Some("O'Hare")])), 1);
    assert_eq!(count(&conn, &clause(&[Some("")])), 1);
    // The string that spells NULL is one row; the three missing values are
    // three others.
    assert_eq!(count(&conn, &clause(&[Some("NULL")])), 1);
    assert_eq!(count(&conn, &clause(&[None])), 3);
    assert_eq!(count(&conn, &clause(&[None, Some("NULL")])), 4);
    assert_eq!(
        count(&conn, &clause(&[Some("\\N"), Some("O'Hare"), Some("")])),
        4
    );

    // A filter over two columns, beside a `where` and a brush, is still one
    // condition DuckDB runs.
    let mut state = ExplorerFilterState::default();
    state.toggle_value("co\"de", Some("\\N".to_owned()));
    state.toggle_value("co\"de", None);
    let combined = state
        .combined_sql(Some("1 = 1 OR 2 = 3"), Some("length(\"co\"\"de\") < 9"))
        .expect("a condition");
    assert_eq!(count(&conn, &combined), 2, "{combined}");

    // A brushed range of each temporal type is a condition DuckDB runs.
    conn.execute_batch(
        "CREATE OR REPLACE TABLE t AS SELECT
            TIMESTAMP '2020-01-01 00:00:00' + to_days(i::INTEGER) AS seen,
            (TIMESTAMP '2020-01-01 00:00:00' + to_days(i::INTEGER))::TIMESTAMPTZ AS zoned,
            (DATE '2020-01-01' + i::INTEGER) AS day,
            (TIME '00:00:00' + to_minutes(i::INTEGER)) AS at
         FROM range(10) r(i);
         SET TimeZone = 'UTC';",
    )
    .expect("the temporal table is made");
    let day = 86_400_000_000i64;
    let start = 1_577_836_800_000_000i64;
    for (column, storage) in [
        ("seen", "TIMESTAMP"),
        ("zoned", "TIMESTAMP WITH TIME ZONE"),
        ("day", "DATE"),
    ] {
        let range = brightfield_shell::explorer_filter::temporal_range(
            column,
            storage,
            start + 2 * day,
            start + 5 * day,
            false,
        );
        assert_eq!(count(&conn, &range.sql), 3, "{}", range.sql);
    }
    let minute = 60_000_000i64;
    let range = brightfield_shell::explorer_filter::temporal_range(
        "at",
        "TIME",
        2 * minute,
        5 * minute,
        true,
    );
    assert_eq!(count(&conn, &range.sql), 4, "{}", range.sql);
}

/// **A click on a value narrows the grid and every other column, the clicked
/// column keeps its other values, a second value joins the first, a click on
/// a chosen value lets it go, and Clear shows the whole table at once.**
#[test]
fn bar_click_multi_select_self_excludes_and_recomputes_sibling_columns() {
    let mut win = airports("crossfilter-click");
    assert_eq!(grid_rows(&win), ROWS);
    toggle_card(&mut win, "country");
    let whole_country = figures(&win.app, "country");
    assert_eq!(value_row(&win.app, "country", "United States").count, 30);
    toggle_card(&mut win, "country");

    toggle_card(&mut win, "iata");
    let whole_iata = figures(&win.app, "iata");
    assert_eq!(value_row(&win.app, "iata", "\\N").count, NO_CODE as u64);
    assert!(whole_iata.iter().all(|(_, _, selected)| !selected));
    let started = win.app.filter_profiles_started();

    click_value(&mut win, "iata", "\\N");
    assert_eq!(
        win.app
            .chart_doc()
            .explorer_filter()
            .combined_sql(None, None)
            .as_deref(),
        Some("\"iata\" = '\\N'")
    );
    assert_eq!(grid_rows(&win), NO_CODE, "{}", win.said());
    assert_eq!(win.app.column_explorer_said(), None, "{}", win.said());
    // The clicked column is drawn over the rows the other conditions keep,
    // which is every row: its values are all still listed, the chosen one
    // marked.
    let iata = value_rows(&win.app, "iata");
    assert_eq!(iata.len(), whole_iata.len());
    assert_eq!(value_row(&win.app, "iata", "LHR").count, 12);
    assert!(value_row(&win.app, "iata", "\\N").selected);
    assert!(!value_row(&win.app, "iata", "LHR").selected);
    let drawn = win.app.column_explorer_drawn().expect("drawn");
    assert!(
        drawn
            .rows
            .iter()
            .find(|row| row.column == "iata")
            .expect("iata's row")
            .filtered,
        "the filtered column's row is marked"
    );
    assert!(drawn.filter_bar.is_some(), "the filter bar is drawn");

    // Every other column describes the 21 rows the filter keeps.
    toggle_card(&mut win, "iata");
    toggle_card(&mut win, "country");
    let country = figures(&win.app, "country");
    assert_ne!(country, whole_country);
    assert_eq!(value_row(&win.app, "country", "Papua New Guinea").count, 15);
    assert_eq!(value_row(&win.app, "country", "Canada").count, 6);
    assert!(country
        .iter()
        .all(|(value, _, _)| *value != CategoryValue::Value("France".to_owned())));
    let altitude = win
        .app
        .column_explorer_drawn()
        .expect("drawn")
        .rows
        .iter()
        .find(|row| row.column == "altitude")
        .expect("altitude's row")
        .summary
        .clone();
    assert!(
        altitude.starts_with("1.5k"),
        "altitude's range is the kept rows': {altitude}"
    );
    toggle_card(&mut win, "country");
    toggle_card(&mut win, "iata");

    // A second value in the same column joins the first.
    click_value(&mut win, "iata", "LHR");
    assert_eq!(
        win.app
            .chart_doc()
            .explorer_filter()
            .combined_sql(None, None)
            .as_deref(),
        Some("\"iata\" IN ('LHR', '\\N')")
    );
    assert_eq!(grid_rows(&win), NO_CODE + 12);
    assert!(value_row(&win.app, "iata", "LHR").selected);

    // A click on a chosen value lets it go.
    click_value(&mut win, "iata", "\\N");
    assert_eq!(
        win.app
            .chart_doc()
            .explorer_filter()
            .combined_sql(None, None)
            .as_deref(),
        Some("\"iata\" = 'LHR'")
    );
    assert_eq!(grid_rows(&win), 12);
    assert!(!value_row(&win.app, "iata", "\\N").selected);

    // A value of another column narrows this one, which still leaves its own
    // filter out: LHR's twelve rows are counted among the country's, however
    // many that is, and never the other way about.
    toggle_card(&mut win, "iata");
    toggle_card(&mut win, "country");
    click_value(&mut win, "country", "United States");
    let both = grid_rows(&win);
    assert!(both <= 12);
    // The country card is drawn under iata's filter alone, so it still lists
    // the countries LHR's rows are in.
    let countries: u64 = value_rows(&win.app, "country")
        .iter()
        .map(|row| row.count)
        .sum();
    assert_eq!(countries, 12);
    toggle_card(&mut win, "country");
    toggle_card(&mut win, "iata");
    // And iata's is drawn under the country's alone.
    let codes: u64 = value_rows(&win.app, "iata")
        .iter()
        .map(|row| row.count)
        .sum();
    assert_eq!(codes, 30);
    assert!(value_row(&win.app, "iata", "LHR").selected);

    // Clear shows the whole table on the frame after the click, from the
    // profiles already held: no read is started for it.
    let reads = win.app.filter_profiles_started();
    assert!(reads > started);
    let clear = control_at(&win, CLEAR_FILTER_LABEL);
    win.click(clear);
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert!(!win.app.grid_rows_profile_under_way());
    assert_eq!(win.app.filter_profiles_started(), reads);
    assert_eq!(grid_rows(&win), ROWS);
    assert_eq!(figures(&win.app, "iata"), whole_iata);
    assert!(win
        .app
        .column_explorer_drawn()
        .expect("drawn")
        .filter_bar
        .is_none());

    // Going back to a condition already read reads nothing either.
    click_value(&mut win, "iata", "\\N");
    assert_eq!(win.app.filter_profiles_started(), reads);
    assert_eq!(grid_rows(&win), NO_CODE);
}

/// **A drag across a numeric histogram keeps the rows in the bins it
/// covers**, and a click on the brushed histogram lets the range go.
#[test]
fn a_histogram_brush_narrows_the_grid_and_a_click_lets_it_go() {
    let mut win = airports("crossfilter-brush");
    toggle_card(&mut win, "altitude");
    let numeric = |win: &Window| {
        let drawn = win.app.column_explorer_drawn().expect("drawn");
        let card = drawn
            .cards
            .iter()
            .find(|card| card.column == "altitude")
            .expect("altitude's card");
        match &card.parts {
            CardParts::Numeric(numeric) => numeric.clone(),
            other => panic!("altitude's card is not numeric: {other:?}"),
        }
    };
    let whole = numeric(&win);
    let plot = whole.histogram;
    assert!(whole.brush.is_none());
    // From the middle of the plot to its right edge: the upper half of the
    // range, which only the airports with no code reach.
    let from = egui::pos2(plot.center().x + 2.0, plot.center().y);
    let to = egui::pos2(plot.right() - 1.0, plot.center().y);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    win.run(vec![
        vec![egui::Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![egui::Event::PointerMoved(egui::pos2(
            (from.x + to.x) / 2.0,
            from.y,
        ))],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
    ]);
    await_rows(&mut win);
    let filter = win.app.chart_doc().explorer_filter().clone();
    let range = filter.range_of("altitude").expect("altitude holds a range");
    assert!(
        range.sql.starts_with("\"altitude\" >= ") && range.sql.contains(" AND \"altitude\" <= "),
        "{}",
        range.sql
    );
    let kept = grid_rows(&win);
    assert!(
        kept > 0 && kept <= NO_CODE,
        "{kept} rows under {}",
        range.sql
    );
    // The brushed column still draws every row's bins, under the brush; the
    // filter bar above it has moved the card down.
    let brushed = numeric(&win);
    let heights = |bars: &[egui::Rect]| {
        bars.iter()
            .map(|bar| bar.height().round())
            .collect::<Vec<_>>()
    };
    assert_eq!(heights(&brushed.bars), heights(&whole.bars));
    let plot = brushed.histogram;
    let brush = brushed.brush.expect("the brush is drawn");
    assert!(brush.left() >= plot.center().x - 1.0 && brush.right() <= plot.right() + 1.0);
    assert!(brush.width() > plot.width() / 4.0);

    win.click(plot.center());
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert_eq!(grid_rows(&win), ROWS);
}

/// **`Keep as filter` makes the explorer's filter the grid's `where`**: the
/// clicked value is retired from the explorer so the rows are not filtered
/// twice, and the thin spine draws the pending mark of a step not yet saved.
#[test]
fn keep_as_filter_promotes_bar_click_and_appends_pending_spine_mark() {
    use brightfield_shell::protocol::ThinMarkKind;
    let mut win = airports("crossfilter-keep");
    let pending = |win: &Window| {
        win.app
            .thin_marks()
            .iter()
            .any(|mark| mark.kind == ThinMarkKind::Pending)
    };
    assert!(!pending(&win));
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "\\N");
    assert_eq!(grid_rows(&win), NO_CODE);
    assert!(
        win.app
            .column_explorer_drawn()
            .expect("drawn")
            .controls
            .iter()
            .any(|control| control.name == KEEP_FILTER_LABEL),
        "the filter bar offers Keep as filter"
    );

    win.frame(
        egui::Modifiers::SHIFT,
        vec![
            egui::Event::Key {
                key: egui::Key::W,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            egui::Event::Text("W".to_owned()),
        ],
    );
    await_rows(&mut win);

    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("\"iata\" = '\\N'"),
        "{}",
        win.said()
    );
    assert!(
        win.app.chart_doc().explorer_filter().is_empty(),
        "the kept value is retired from the explorer"
    );
    assert!(!win.app.chart_doc().selection_active());
    assert_eq!(grid_rows(&win), NO_CODE, "the rows are filtered once");
    assert!(win.app.chart_doc().grid_view_unrecorded());
    assert!(
        pending(&win),
        "the thin spine draws the pending mark: {:?}",
        win.app.thin_marks()
    );
    // The explorer now describes the rows the kept `where` keeps, iata's own
    // values included: a `where` is not left out of the column it names.
    let iata = value_rows(&win.app, "iata");
    assert_eq!(iata.len(), 1, "{iata:?}");
    assert!(!iata[0].selected);
    assert!(win
        .app
        .column_explorer_drawn()
        .expect("drawn")
        .filter_bar
        .is_none());
}

/// **The rows a filter keeps are profiled only while the grid or the Columns
/// tab is drawn**: over a chart too short to list its rows, with the rail on
/// Inspector, a filter starts no read, and the read is made when the grid comes back.
#[test]
fn a_filter_reads_nothing_while_neither_the_grid_nor_the_columns_tab_is_drawn() {
    let mut win = airports("crossfilter-hidden");
    let tall = win.screen;
    win.screen.max.y = win.screen.min.y + 480.0;
    win.press("cmd-alt-c");
    win.app.set_right_rail_tab(RightRailTab::Inspector);
    win.settle();
    assert_eq!(
        win.app.split_partner(),
        None,
        "the rows beside the chart are shut"
    );
    assert!(
        win.app.canvas_panes().pane("rows").is_none(),
        "fixture check: rows are listed beneath the chart"
    );
    assert_ne!(
        win.app.canvas_holds().view(),
        Some(brightfield_shell::protocol::NodeView::Grid),
        "the canvas shows the chart alone"
    );
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Inspector);
    let started = win.app.filter_profiles_started();
    assert!(win
        .app
        .chart_doc_mut()
        .toggle_explorer_value("iata", Some("\\N".to_owned())));
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(vec![Vec::new()]);
    }
    assert_eq!(win.app.filter_profiles_started(), started);
    assert!(!win.app.grid_rows_profile_under_way());

    win.screen = tall;
    win.press("cmd-alt-g");
    win.app.set_right_rail_tab(RightRailTab::Columns);
    await_rows(&mut win);
    assert_eq!(win.app.filter_profiles_started(), started + 1);
    assert_eq!(grid_rows(&win), NO_CODE);
    toggle_card(&mut win, "country");
    assert_eq!(value_row(&win.app, "country", "Papua New Guinea").count, 15);
}

/// **A filter the engine refuses is taken back and the refusal stays for the
/// window's banner**, though taking it back is itself a publish that lands.
#[test]
fn a_refused_filter_is_taken_back_and_its_fault_is_kept() {
    let mut win = airports("crossfilter-refused");
    assert!(win.app.chart_doc().chart_fault().is_none());
    assert!(!win.app.chart_doc_mut().set_explorer_range(
        "no_such_column",
        brightfield_shell::explorer_filter::numeric_range("no_such_column", 0.0, 1.0, true),
    ));
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert!(
        win.app.chart_doc().chart_fault().is_some(),
        "the refusal is kept for the banner"
    );
    win.settle();
    assert_eq!(grid_rows(&win), ROWS);
    // A filter that lands afterwards is a new picture, and clears it.
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "LHR");
    assert!(win.app.chart_doc().chart_fault().is_none());
    assert_eq!(grid_rows(&win), 12);
}

/// **Each filtered column's card is re-binned under the condition its listed
/// profile was read under**: with two columns filtered, each under the
/// other's.
#[test]
fn a_filtered_columns_card_is_rebinned_under_the_other_columns_filter() {
    let mut win = airports("crossfilter-own");
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "LHR");
    assert_eq!(
        win.app.explorer_card_conditions(),
        &[("iata".to_owned(), None)],
        "nothing else narrows iata, so its card is the whole table's"
    );
    assert!(win.app.chart_doc_mut().set_explorer_range(
        "altitude",
        brightfield_shell::explorer_filter::numeric_range("altitude", 0.0, 5000.0, true),
    ));
    await_rows(&mut win);
    let conditions = win.app.explorer_card_conditions().to_vec();
    assert_eq!(conditions.len(), 2, "{conditions:?}");
    let under = |column: &str| {
        conditions
            .iter()
            .find(|(name, _)| name == column)
            .and_then(|(_, condition)| condition.clone())
            .unwrap_or_else(|| panic!("{column} has no condition: {conditions:?}"))
    };
    assert_eq!(under("altitude"), "\"iata\" = 'LHR'");
    assert!(
        under("iata").starts_with("\"altitude\" >= "),
        "{}",
        under("iata")
    );
}

/// **A filter that keeps no rows is a filter, not a refusal**: it stays
/// applied, the grid shows no rows, and no fault is raised.
#[test]
fn a_filter_that_keeps_no_rows_stays_applied() {
    let mut win = airports("crossfilter-empty");
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "LHR");
    assert_eq!(grid_rows(&win), 12);
    // No airport with a code is above 800 feet.
    assert!(win.app.chart_doc_mut().set_explorer_range(
        "altitude",
        brightfield_shell::explorer_filter::numeric_range("altitude", 1000.0, 1400.0, false),
    ));
    await_rows(&mut win);
    assert!(win.app.chart_doc().explorer_filter().filters("altitude"));
    assert!(
        win.app.chart_doc().chart_fault().is_none(),
        "{:?}",
        win.app.chart_doc().chart_fault()
    );
    assert_eq!(grid_rows(&win), 0);
    // And a range in a gap of the column's values, alone.
    assert!(win.app.chart_doc_mut().clear_explorer_column("iata"));
    assert!(win.app.chart_doc_mut().set_explorer_range(
        "altitude",
        brightfield_shell::explorer_filter::numeric_range("altitude", 900.0, 1400.0, false),
    ));
    await_rows(&mut win);
    assert!(win.app.chart_doc().chart_fault().is_none());
    assert_eq!(grid_rows(&win), 0);
}

/// **The filter bar's own `Keep as filter` does what the key does.**
#[test]
fn the_filter_bar_keeps_the_filter_by_a_click() {
    let mut win = airports("crossfilter-keep-click");
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "LHR");
    let keep = control_at(&win, KEEP_FILTER_LABEL);
    win.click(keep);
    await_rows(&mut win);
    assert_eq!(
        win.app.chart_doc().grid_view().condition.as_deref(),
        Some("\"iata\" = 'LHR'")
    );
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert_eq!(grid_rows(&win), 12);
}

/// **An answer to a filter the reader has let go of is never drawn**: a read
/// held on its worker while the filter is cleared is stopped, and the
/// explorer shows the whole table's figures, not that read's, once the
/// worker is let go. Another document forgets the filter altogether.
#[test]
fn stale_worker_response_after_swap_is_discarded() {
    let mut win = airports("crossfilter-stale");
    toggle_card(&mut win, "iata");
    toggle_card(&mut win, "country");
    let whole_country = figures(&win.app, "country");

    win.app.chart_doc().hold_preview_reads(true);
    let at = value_row(&win.app, "iata", "\\N").rect.center();
    win.click(at);
    assert!(
        win.app.grid_rows_profile_under_way(),
        "the read is held on its worker"
    );
    assert_eq!(win.app.column_explorer_said(), Some(FILTER_READING));
    let discarded = win.app.filter_profiles_discarded();

    // The reader lets the filter go while the read is still held.
    let clear = control_at(&win, CLEAR_FILTER_LABEL);
    win.click(clear);
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert!(!win.app.grid_rows_profile_under_way());
    assert_eq!(win.app.filter_profiles_discarded(), discarded + 1);
    win.app.chart_doc().hold_preview_reads(false);
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(vec![Vec::new()]);
    }
    assert_eq!(win.app.column_explorer_said(), None);
    assert_eq!(
        figures(&win.app, "country"),
        whole_country,
        "the stopped read's figures were drawn"
    );
    assert_eq!(grid_rows(&win), ROWS);

    // A filter held as another document arrives is that document's no more.
    click_value(&mut win, "iata", "\\N");
    assert!(!win.app.chart_doc().explorer_filter().is_empty());
    let other = scenes::data_file_of("crossfilter-other", "airport_altitudes.csv");
    let path = other
        .app
        .protocol_model()
        .source()
        .expect("the other file's source")
        .data
        .clone();
    drop(other);
    win.open_path(&path);
    win.settle();
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert!(!win.app.grid_rows_profile_under_way());
    assert_eq!(win.app.column_explorer_said(), None, "{}", win.said());
}

/// The housing sample saved as a Protocol with one filter step that has not
/// run.
fn an_unrun_filter(dir: &std::path::Path) {
    const SAMPLE: &str = "california_housing_sample.csv";
    let opened = brightfield_shell::data_file::open(&dir.join(SAMPLE).to_string_lossy())
        .expect("the sample opens");
    opened.protocol.save_to(dir).expect("the Protocol saves");
    brightfield_shell::operation::record(
        &crate::support::operations::runner(),
        dir,
        "filter-rows",
        "california_housing_sample",
        "old",
        &[("where", "house_age > 40")],
    )
    .expect("arc records old");
}

/// **An unrun step's cards take no click and say the step must run first.**
#[test]
fn an_unrun_step_disables_clicks_and_says_to_run_it() {
    let mut win = OpWindow::on_copy_prepared("california_housing_sample.csv", an_unrun_filter);
    win.show_grid_of("old");
    let started = std::time::Instant::now();
    while win.app.column_explorer_said() != Some(UNRUN_NOTICE) {
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
        std::thread::sleep(std::time::Duration::from_millis(5));
        win.run(Vec::new());
    }
    assert_eq!(
        win.app.chart_doc().explorer_filter_refusal(),
        Some(RUN_TO_BRUSH)
    );
    let at = win
        .app
        .column_explorer_drawn()
        .expect("the explorer drew")
        .rows
        .iter()
        .find(|row| row.column == "house_age")
        .expect("house_age's row")
        .name_rect
        .center();
    win.click(at);
    let (plot, note) = {
        let drawn = win.app.column_explorer_drawn().expect("drawn");
        let card = drawn
            .cards
            .iter()
            .find(|card| card.column == "house_age")
            .expect("house_age's card");
        let plot = match &card.parts {
            CardParts::Numeric(numeric) => numeric.histogram,
            other => panic!("house_age's card is not numeric: {other:?}"),
        };
        assert!(
            drawn
                .controls
                .iter()
                .all(|control| !control.name.starts_with("Brush a range")),
            "the histogram offers no brush"
        );
        (plot, card.filter_note.clone())
    };
    assert_eq!(note.as_deref(), Some(RUN_TO_BRUSH));

    // A drag across the histogram changes nothing.
    let from = egui::pos2(plot.left() + 4.0, plot.center().y);
    let to = egui::pos2(plot.right() - 4.0, plot.center().y);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };
    for events in [
        vec![egui::Event::PointerMoved(from)],
        vec![button(from, true)],
        vec![egui::Event::PointerMoved(to)],
        vec![button(to, false)],
        Vec::new(),
    ] {
        win.run(events);
    }
    assert!(win.app.chart_doc().explorer_filter().is_empty());
    assert_eq!(win.app.column_explorer_said(), Some(UNRUN_NOTICE));
}

/// **A filter whose rows cannot be profiled says the explorer shows the
/// whole table's figures**, while the grid still shows the rows it keeps.
#[test]
fn preview_limit_shows_explicit_whole_table_notice() {
    let mut win = airports("crossfilter-limit");
    toggle_card(&mut win, "country");
    let whole_country = figures(&win.app, "country");
    toggle_card(&mut win, "country");
    // No file is this small: every read of the filtered rows is refused as a
    // file over the preview's size is.
    win.app.chart_doc_mut().set_preview_file_limit(1);
    toggle_card(&mut win, "iata");
    click_value(&mut win, "iata", "\\N");
    assert_eq!(
        win.app.column_explorer_said(),
        Some(WHOLE_TABLE_NOTICE),
        "{}",
        win.said()
    );
    assert_eq!(grid_rows(&win), NO_CODE, "the grid still narrows");
    assert!(value_row(&win.app, "iata", "\\N").selected);
    // A second filtered column's card is drawn from the whole table's
    // profile too, so its `log` picture is read over the whole table, not
    // over the rows the first filter keeps.
    assert!(win.app.chart_doc_mut().set_explorer_range(
        "altitude",
        brightfield_shell::explorer_filter::numeric_range("altitude", 0.0, 5000.0, true),
    ));
    await_rows(&mut win);
    assert_eq!(win.app.column_explorer_said(), Some(WHOLE_TABLE_NOTICE));
    assert_eq!(win.app.explorer_card_conditions(), &[]);
    assert!(win.app.chart_doc_mut().clear_explorer_column("altitude"));
    await_rows(&mut win);
    toggle_card(&mut win, "iata");
    toggle_card(&mut win, "country");
    assert_eq!(
        figures(&win.app, "country"),
        whole_country,
        "the figures are the whole table's, and the notice says so"
    );
}
