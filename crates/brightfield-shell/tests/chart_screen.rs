//! **The screen a chart is read on**: the picture has the canvas's width, a
//! few of the rows it reads stand beneath it, and the charts of the columns it
//! does not place stand open in the right rail. Split still puts the rows
//! beside it, and only when asked.

use brightfield_shell::column_explorer::CardDrawn;
use brightfield_shell::protocol::NodeView;
use brightfield_shell::window::{rows_beneath_rects, CanvasHolds, RightRailTab, CANVAS_PANE_GAP};
use brightfield_shell::window::{Boot, Filled};
use brightfield_workbench::arrangement::INSPECTOR_RAIL;

use crate::support::scenes;

/// The window over a data file of nine number columns, at `size`, on Chart.
fn on_chart(size: egui::Vec2) -> scenes::Window {
    on_chart_of("california_housing_sample.csv", size)
}

/// The window over the test data file `name`, at `size`, on Chart.
fn on_chart_of(name: &str, size: egui::Vec2) -> scenes::Window {
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    on_chart_over(&data.join(name), size)
}

/// The window over `file`, at `size`, on Chart.
fn on_chart_over(file: &std::path::Path, size: egui::Vec2) -> scenes::Window {
    let boot = Boot::data_file(file.to_str().expect("utf-8 path")).expect("the file opens");
    let mut win = scenes::Window::open(boot);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    win.settle();
    win.press("cmd-alt-c");
    win.settle();
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { .. }),
        "Chart did not open the chart: {:?}",
        win.app.canvas_holds()
    );
    win
}

/// The columns whose cards stand open in the rail, top to bottom.
fn open_cards(win: &scenes::Window) -> Vec<String> {
    win.app.column_explorer_drawn().map_or_else(Vec::new, |d| {
        d.cards
            .iter()
            .map(|c: &CardDrawn| c.column.clone())
            .collect()
    })
}

const FULL: egui::Vec2 = egui::vec2(1440.0, 900.0);
const SMALLEST: egui::Vec2 = egui::vec2(960.0, 640.0);

#[test]
fn chart_leads_with_the_picture_over_a_few_of_its_rows() {
    for size in [FULL, SMALLEST] {
        let win = on_chart(size);
        assert!(!win.app.split_is_open(), "{size:?}: opened split");
        assert!(win.app.rows_beneath(), "{size:?}: no rows beneath");
        let panes = win.app.canvas_panes();
        let chart = panes.pane("map").expect("the chart drew").rect;
        let rows = panes.pane("rows").expect("the rows drew beneath").rect;
        assert!(panes.pane("grid").is_none(), "{size:?}: a second pane drew");
        assert!(
            (chart.width() - rows.width()).abs() < 1.0,
            "{size:?}: the picture {chart:?} is not as wide as its rows {rows:?}"
        );
        assert!(
            rows.top() >= chart.bottom() + CANVAS_PANE_GAP - 1.0,
            "{size:?}: the rows {rows:?} run into the picture {chart:?}"
        );
        assert!(
            chart.height() > 1.3 * rows.height(),
            "{size:?}: the picture ({}) does not lead its rows ({})",
            chart.height(),
            rows.height()
        );
        let grid = win.app.chart_doc().grid_drawn().expect("rows were listed");
        assert!(
            grid.on_screen() >= 3,
            "{size:?}: {} columns",
            grid.on_screen()
        );
        // The rows are the chart's, so its header is the one header, and says
        // how many it reads.
        // At the smallest window the count gives way to New chart, and the
        // rows' own footer still says it.
        let counts_rows = |(at, said): &(egui::Rect, String)| {
            said.contains("rows")
                && (size == SMALLEST || at.center().y < chart.center().y)
                && chart.x_range().contains(at.center().x)
        };
        assert!(
            win.drawn.iter().any(counts_rows),
            "{size:?}: the rows are not counted"
        );
        assert_eq!(win.app.filled_button(), Filled::None, "{size:?}");
        // At the smallest window the long title gives way to New chart.
        assert!(
            win.app.new_chart_button_drawn().is_some(),
            "{size:?}: New chart is not in the chart's header"
        );
    }
}

#[test]
fn the_rows_beneath_never_crowd_the_picture_out() {
    let body = |h: f32| egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(700.0, h));
    let mut listed = false;
    for height in (120..1400).step_by(20) {
        let body = body(height as f32);
        let (chart, rows) = rows_beneath_rects(body);
        assert!(body.contains_rect(chart), "{height}: {chart:?}");
        let Some(rows) = rows else {
            assert_eq!(chart, body, "{height}: room was left with no rows in it");
            assert!(!listed, "{height}: a taller canvas lost its rows");
            continue;
        };
        listed = true;
        assert!(body.contains_rect(rows), "{height}: {rows:?}");
        assert!(
            chart.height() >= (0.6 * body.height()).max(380.0) - 1.0,
            "{height}: the picture keeps {} of {}",
            chart.height(),
            body.height()
        );
    }
    assert!(listed, "no height lists any rows");
}

#[test]
fn split_puts_the_rows_beside_the_chart_and_closing_it_puts_them_back_beneath() {
    let mut win = on_chart(FULL);
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(win.app.split_partner().is_some());
    assert!(!win.app.rows_beneath());
    let panes = win.app.canvas_panes();
    let chart = panes.pane("map").expect("the chart drew").rect;
    let grid = panes.pane("grid").expect("the grid drew beside it").rect;
    assert!(panes.pane("rows").is_none(), "the rows drew twice");
    assert!(
        chart.right() <= grid.left() || grid.right() <= chart.left(),
        "{chart:?} and {grid:?} are not side by side"
    );
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(win.app.canvas_panes().pane("rows").is_some());
    assert!(win.app.canvas_panes().pane("grid").is_none());
}

#[test]
fn grid_opens_the_whole_table_from_a_chart() {
    let mut win = on_chart(FULL);
    win.press("cmd-alt-g");
    win.settle();
    assert!(matches!(
        win.app.canvas_holds(),
        CanvasHolds::View {
            view: NodeView::Grid,
            ..
        }
    ));
    assert!(win.app.canvas_panes().pane("rows").is_none());
    assert_eq!(open_cards(&win), Vec::<String>::new(), "cards stayed open");
}

#[test]
fn the_rail_opens_the_first_three_columns_the_chart_does_not_place() {
    let win = on_chart(FULL);
    assert!(!win.app.rail_is_collapsed(INSPECTOR_RAIL));
    assert_eq!(win.app.right_rail_tab(), RightRailTab::Columns);
    // The chart is the map of longitude and latitude.
    assert_eq!(
        open_cards(&win),
        ["median_income", "house_age", "avg_rooms"],
        "the linked cards"
    );
    let rail = win.app.column_explorer_drawn().expect("the rail drew");
    let last = rail.cards.last().expect("a card");
    assert!(
        rail.list_rect.contains_rect(last.rect.shrink(1.0)),
        "the third card {:?} is cut off by {:?}",
        last.rect,
        rail.list_rect
    );
}

#[test]
fn a_linked_card_the_reader_closes_stays_closed_and_one_they_open_is_theirs() {
    let mut win = on_chart(FULL);
    let row = |win: &scenes::Window, name: &str| {
        win.app
            .column_explorer_drawn()
            .and_then(|d| d.rows.iter().find(|r| r.column == name))
            .unwrap_or_else(|| panic!("no row for {name}"))
            .rect
            .center()
    };
    win.click(row(&win, "house_age"));
    win.settle();
    assert_eq!(open_cards(&win), ["median_income", "avg_rooms"]);
    // With one card left the fourth row stands clear of the rail's foot.
    win.click(row(&win, "avg_rooms"));
    win.settle();
    win.click(row(&win, "avg_bedrooms"));
    win.settle();
    assert_eq!(open_cards(&win), ["median_income", "avg_bedrooms"]);
    // Leaving the chart closes the window's cards and leaves the reader's.
    win.press("cmd-alt-g");
    win.settle();
    assert_eq!(open_cards(&win), ["avg_bedrooms"]);
}

#[test]
fn placing_a_linked_column_on_an_axis_moves_the_cards_on() {
    use brightfield_workbench::channel::ShelfChannel;

    let mut win = on_chart(FULL);
    let table = win
        .app
        .protocol_model()
        .source()
        .expect("the file is held")
        .profiles
        .clone();
    let before = open_cards(&win);
    assert_eq!(before[0], "median_income");
    assert!(
        win.app
            .chart_doc_mut()
            .keep_shelf_column(0, ShelfChannel::X, "median_income", &table),
        "the shelf refused the column: {}",
        win.said()
    );
    win.settle();
    let after = open_cards(&win);
    assert!(
        !after.contains(&"median_income".to_owned()),
        "a column on x is still linked: {after:?}"
    );
    assert_eq!(after.len(), 3, "{after:?}");
}

/// The two tables with `files` beside them, on the chart or dashboard whose
/// Which chart row reads `row`.
fn on_saved(stem: &str, files: &[(&str, &str)], row: &str) -> scenes::Window {
    let win = open_saved(stem, files, row);
    assert!(win.app.rows_beneath(), "no rows beneath: {}", win.said());
    win
}

/// [`on_saved`], whether or not the chart has rows beneath it.
fn open_saved(stem: &str, files: &[(&str, &str)], row: &str) -> scenes::Window {
    let mut win = scenes::two_tables(stem, files);
    win.screen = egui::Rect::from_min_size(egui::Pos2::ZERO, FULL);
    win.settle();
    win.press("cmd-alt-g");
    win.press("cmd-alt-c");
    let rows = win.app.which_chart_choices().expect("the sheet's rows");
    let at = rows
        .iter()
        .position(|r| r == row)
        .unwrap_or_else(|| panic!("the sheet offers no {row}: {rows:?}"));
    for _ in 0..at {
        win.key(egui::Key::ArrowDown);
    }
    win.key(egui::Key::Enter);
    win.settle();
    win
}

/// A chart over two tables lists rows beneath it only where they are the rows
/// of the table its header counts.
#[test]
fn a_chart_whose_rows_are_another_tables_lists_none_beneath() {
    const PRICES: &str = "  - mark: dot\n    data: { from: prices }\n    x: beds\n    y: price\n";
    const BANDS: &str =
        "  - mark: dot\n    data: { from: price_bands }\n    x: total\n    y: total\n";
    let own = format!("plot:\n{PRICES}{BANDS}");
    let mut win = on_saved("rows-own", &[("charts/a.yaml", &own)], "a · chart");
    let live = win.app.chart_doc().live_dashboard().expect("a live chart");
    assert_eq!(live.rows_source(), Some("prices"));
    assert!(win.app.canvas_panes().pane("rows").is_some());

    // With its own table's layer gone, the rows are the other's.
    let ctx = win.ctx.clone();
    assert!(win.app.remove_shelf_layer(&ctx, 0), "{}", win.said());
    win.settle();
    let live = win.app.chart_doc().live_dashboard().expect("a live chart");
    assert_eq!(live.rows_source(), Some("price_bands"), "fixture check");
    assert!(!win.app.rows_beneath());

    // So are they where the file reads the other table by a name of its own.
    let named = format!(
        "data:\n  bands: 'SELECT total AS price FROM price_bands'\nplot:\n{PRICES}{}",
        BANDS
            .replace("from: price_bands", "from: bands")
            .replace("total", "price")
    );
    let mut win = on_saved("rows-named", &[("charts/a.yaml", &named)], "a · chart");
    let ctx = win.ctx.clone();
    assert!(win.app.remove_shelf_layer(&ctx, 0), "{}", win.said());
    win.settle();
    let live = win.app.chart_doc().live_dashboard().expect("a live chart");
    assert_eq!(live.rows_source(), Some("bands"), "fixture check");
    assert!(!win.app.rows_beneath());
    // A name for a query of the canvas's own table still lists its rows.
    on_saved(
        "rows-renamed",
        &[(
            "charts/a.yaml",
            "data:\n  mine: 'SELECT * FROM prices'\nplot:\n  - mark: dot\n    \
             data: { from: mine }\n    x: beds\n    y: price\n",
        )],
        "a · chart",
    );

    // Rows written on the first mark are no table's.
    let inline = format!("plot:\n  - mark: ruleY\n    data: [15]\n{PRICES}");
    let win = open_saved("rows-inline", &[("charts/a.yaml", &inline)], "a · chart");
    let live = win.app.chart_doc().live_dashboard().expect("a live chart");
    assert_eq!(live.rows_source(), None, "fixture check");
    assert!(!win.app.rows_beneath());

    let other = format!("plot:\n{BANDS}{PRICES}");
    let mut win = open_saved("rows-other", &[("charts/a.yaml", &other)], "a · chart");
    assert!(
        matches!(win.app.canvas_holds(), CanvasHolds::Dashboard { table, .. } if table.ends_with("prices")),
        "fixture check: {:?}",
        win.app.canvas_holds()
    );
    let live = win.app.chart_doc().live_dashboard().expect("a live chart");
    assert_eq!(live.rows_source(), Some("price_bands"), "fixture check");
    assert!(!win.app.rows_beneath());
    assert!(win.app.canvas_panes().pane("rows").is_none());
    // Split is still there for whoever asks for the rows.
    win.app.open_queue().ask_verb("split-canvas");
    win.settle();
    assert!(win.app.canvas_panes().pane("grid").is_some());
}

/// A second mark over the same table, and a plot a dashboard names from a
/// chart file, put their columns on the axes as a chart's one mark does.
#[test]
fn a_column_any_mark_puts_on_an_axis_is_not_a_linked_chart() {
    const ONE: &str =
        "plot:\n  - mark: dot\n    data: { from: prices }\n    x: beds\n    y: beds\n";
    const TWO: &str =
        "plot:\n  - mark: dot\n    data: { from: prices }\n    x: beds\n    y: beds\n  \
                       - mark: line\n    data: { from: prices }\n    x: beds\n    y: price\n";
    const PRICE: &str =
        "plot:\n  - mark: dot\n    data: { from: prices }\n    x: beds\n    y: price\n";
    let one = on_saved("cards-one", &[("charts/a.yaml", ONE)], "a · chart");
    assert_eq!(open_cards(&one), ["price"], "price is on no axis here");
    let two = on_saved("cards-two", &[("charts/a.yaml", TWO)], "a · chart");
    assert_eq!(open_cards(&two), Vec::<String>::new());
    // A mark over another table's column of the same name puts none of this
    // table's columns on an axis.
    const OTHER_SECOND: &str =
        "data:\n  bands: 'SELECT total AS price FROM price_bands'\nplot:\n  \
         - mark: dot\n    data: { from: prices }\n    x: beds\n    y: beds\n  \
         - mark: dot\n    data: { from: bands }\n    x: price\n    y: price\n";
    let other = on_saved(
        "cards-other",
        &[("charts/a.yaml", OTHER_SECOND)],
        "a · chart",
    );
    assert_eq!(open_cards(&other), ["price"]);
    // A bin and an expression put the column they are of on x.
    // `beds` numbers the rows, so `price` is the one column a card could show.
    for (stem, mark, x) in [
        ("cards-bin", "rectY", "{ bin: price }"),
        ("cards-expression", "barY", "{ sql: 'price / 1e3' }"),
    ] {
        let chart = format!(
            "plot:\n  - mark: {mark}\n    data: {{ from: prices }}\n    x: {x}\n    y: {{ count: }}\n"
        );
        let win = on_saved(stem, &[("charts/a.yaml", &chart)], "a · chart");
        assert_eq!(open_cards(&win), Vec::<String>::new(), "{x}");
    }
    // So does a parameter that names the column.
    for (stem, x) in [
        ("cards-param", "{ column: $metric }"),
        ("cards-param-sql", "{ sql: '$$metric / 1e3' }"),
    ] {
        let chart = format!(
            "params:\n  metric: price\nplot:\n  - mark: dot\n    data: {{ from: prices }}\n    \
             x: {x}\n    y: beds\n"
        );
        let win = on_saved(stem, &[("charts/a.yaml", &chart)], "a · chart");
        assert_eq!(open_cards(&win), Vec::<String>::new(), "{x}");
    }
    let named = on_saved(
        "cards-named",
        &[
            ("charts/a.yaml", PRICE),
            ("dashboards/d.yaml", "vconcat:\n  - chart: a\n"),
        ],
        "d · dashboard",
    );
    assert_eq!(open_cards(&named), Vec::<String>::new());
}

#[test]
fn a_lineage_column_is_not_a_linked_chart() {
    let mut csv = String::from("__source_row,lat,lon,height,weight\n");
    for i in 0..40 {
        // Row numbers that repeat, as those of a table loaded from two files do.
        csv.push_str(&format!(
            "{},{}.5,{}.25,{}.5,{}.75\n",
            i % 20 + 1,
            i % 30,
            i % 25 + 100,
            i * 7 % 31,
            i * 11 % 37
        ));
    }
    let dir = scenes::scratch().join(format!("lineage-card-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let file = dir.join("two_files.csv");
    std::fs::write(&file, csv).expect("the file writes");
    let win = on_chart_over(&file, FULL);
    let cards = open_cards(&win);
    assert!(!cards.is_empty(), "no card stands open beside the chart");
    assert!(!cards.contains(&"__source_row".to_owned()), "{cards:?}");
}

#[test]
fn a_column_that_numbers_the_rows_is_not_a_linked_chart() {
    let win = on_chart_of("orders_by_country.csv", FULL);
    assert!(
        !open_cards(&win).contains(&"id".to_owned()),
        "{:?}",
        open_cards(&win)
    );
}
